use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use utoipa::OpenApi;
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;
use uuid::Uuid;

use crate::asking::{self, Asking};
use crate::db::{let_go, lock_key};
use crate::developer::{self, parts};
use crate::directory::{self, Directory, Question};
use crate::error::{Error, Result};
use crate::files::Files;
use crate::hosted::Place;
use crate::hosted::teams::{Team, help};
use crate::moves::{self, after, again, balances, connections, feeds, look, owner, payers, proof, shares, sheet, steps, turn};
use crate::reader::outside::{self, Outside};
use crate::sign_in_rule;
use crate::signin::{self, Install};
use crate::{
    access, check_in_screens, connected, connectors, desk, documents, entry_find, floor, keeping, machines, members_look, messages, routing, sale_find, sales,
    scan_screen, seal, signature_rules, signing, stock, stock_find, texts, webhooks,
};
use crate::{
    adults, billing, blocks, bulk, change, club_find, club_page, club_sets, companies, company_find, content, events, export, family, imports, jobs, keys,
    list_export, long_jobs, mapping, memberships, merge, moving_payments, overview, passkeys, people, people_find, plan_find, plans, providers, ready, regions,
    reports, schedule, setup, staff, staff_find, staff_passkeys, updates, views, watch, web,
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
    /// Reads the databases of other systems. None where a function outside the network does.
    pub reader: Option<Arc<Outside>>,
    /// The one address the reader calls from, while the install has one.
    pub reads_from: Option<String>,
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

impl App {
    /// With nothing around it. Whoever has more to give sets it: `App { reader, ..App::new(pool, files, work) }`.
    pub fn new(pool: PgPool, files: Files, work: Work) -> Self {
        Self {
            pool,
            files,
            work,
            secure_cookie: false,
            sign_in: Arc::default(),
            directory: None,
            reader: None,
            reads_from: None,
            may_call: Arc::default(),
            address: None,
            asking: Asking::default(),
            place: None,
            team: None,
        }
    }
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
    /// Sends the code of a member's visit to the sign-in page.
    MemberCode(Uuid),
    /// Writes down that the sign-in page refused somebody.
    MemberRefused(Uuid, developer::oauth::Refused),
    /// A switch, or the way back.
    Turn(Uuid),
    /// Billing runs nobody is at, new deliveries from the systems that are followed, and pages payers have open.
    Follow,
    /// Changes to memberships whose day has come.
    Memberships,
    PriceIncrease(Uuid),
    Tidy,
    Schedule,
    /// Looks at what happened, for messages, letters and webhooks.
    Route,
    /// Sends what is due.
    Send,
    /// Reads what became of something sent.
    Word(Uuid),
    /// Work out a billing run.
    Preview(Uuid),
    /// Bill and charge what is left of one.
    Bill(Uuid),
    /// An answer from a payment provider.
    Heard(Uuid),
    /// A reply of a club's current system that came after whoever asked had gone.
    Carried(Uuid),
    /// Looks for what comes up, and reminds of it.
    Remind,
    /// Reads what the domain of a sender says about it.
    Sender(Uuid),
    /// Deletes papers whose time is up.
    Keep,
    /// Counts who has to sign what, and has not.
    Signatures,
    /// Look stored ways to pay up at their provider.
    Prove(Uuid),
    /// Something somebody asked for on a page and waits for.
    Long(Uuid),
}

/// A job that waits for its time.
#[derive(Serialize, Deserialize)]
pub struct Later {
    pub at: DateTime<Utc>,
    pub job: Job,
}

type Step<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

impl App {
    pub(crate) fn team_id(&self) -> Option<Uuid> {
        self.team.as_ref().map(|t| t.id)
    }

    /// Hands saved events on. A failure is only logged: the next change, or the daily tidy, sends them.
    pub async fn publish(&self) {
        if let Err(e) = Box::pin(content::arrive(self)).await {
            tracing::error!(error = %e, "versions whose day has come were not noted yet");
        }
        if self.place.is_some() {
            if let Err(e) = Box::pin(routing::stay(self)).await {
                tracing::error!(error = %e, "a copy of the demo does not show its messages yet");
            }
            return;
        }
        match events::publish(&self.pool, &self.files, self.team_id()).await {
            Ok(0) => {}
            Ok(_) => {
                if let Err(e) = self.pass_on().await {
                    tracing::error!(error = %e, "events have not set anything off yet");
                }
            }
            Err(e) => tracing::error!(error = %format!("{e:#}"), "events were saved but not handed on yet"),
        }
        if let Err(e) = Box::pin(developer::notice::tell(self)).await {
            tracing::error!(error = %e, "somebody could not be told that their email was changed");
        }
    }

    async fn pass_on(&self) -> Result<()> {
        if self.work != Work::Caller && routing::anything_wanted(self).await? {
            self.start(Job::Route).await?;
        }
        Ok(())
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

    /// Asks the reader something. The answer is found under this id.
    pub async fn read(&self, id: Uuid, question: outside::Question) -> Result<()> {
        if self.place.is_some() {
            let read = outside::act_in_the_demo(&self.files, id, question).await?;
            return if read { Ok(()) } else { Err(Error::conflict("The demo reads no other system.")) };
        }
        let Some(reader) = self.reader.clone() else { return Ok(outside::send(&self.files, id, &question).await?) };
        if self.work == Work::Caller {
            return Ok(reader.act(&self.files, id, question, None).await?);
        }
        let files = self.files.clone();
        tokio::spawn(async move {
            if let Err(e) = reader.act(&files, id, question, None).await {
                tracing::error!(error = %format!("{e:#}"), "the reader's answer was lost");
            }
        });
        Ok(())
    }

    /// Whether this program may call other addresses itself.
    pub fn calls_out(&self) -> bool {
        self.work != Work::Queue && self.place.is_none()
    }

    /// Refuses to send something from a copy of the demo.
    pub fn may_send(&self) -> Result<()> {
        if self.place.is_some() {
            return Err(Error::conflict("Nothing is sent from the demo. Your own Harbor sends it."));
        }
        Ok(())
    }

    /// Refuses somebody's photo or paper in a copy of the demo.
    pub fn may_keep_files(&self) -> Result<()> {
        if self.place.is_some() {
            return Err(Error::conflict("The demo takes no photos or papers. Your own Harbor does."));
        }
        Ok(())
    }

    /// Asks to be woken when the next thing is due, so that the database can sleep until then.
    pub async fn wake(&self, at: DateTime<Utc>) -> Result<()> {
        if self.work == Work::Queue {
            let key = format!("outgoing/wake-{}.json", at.format("%Y%m%d%H%M"));
            if self.files.get(&key).await?.is_none() {
                self.files.put(&key, serde_json::to_vec(&at)?).await?;
            }
        }
        Ok(())
    }

    /// Keeps a program that runs by itself at it: what is due is sent within seconds.
    pub async fn keep_sending(self) {
        let mut every = tokio::time::interval(Duration::from_secs(10));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            if let Err(e) = routing::route(&self).await {
                tracing::error!(error = %e, "something could not be sent");
            }
            if let Err(e) = connected::command::due(&self).await {
                tracing::error!(error = %e, "requests to another system could not go on");
            }
        }
    }

    /// Boxed, because a job can start another.
    pub fn start(&self, job: Job) -> Step<'_> {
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

    /// Goes on with a run at a time. A program that runs by itself looks for such runs every minute anyway.
    /// Asked for more than once in a minute it happens once. A long wait goes in steps, because a file that rests in the queue
    /// for half an hour looks like a message that nobody sends.
    async fn bill_later(&self, run: Uuid, at: DateTime<Utc>) -> Result<()> {
        if self.work == Work::Queue {
            let at = at.min(Utc::now() + Duration::from_secs(600));
            let key = format!("outgoing/later-{run}-{}.json", at.format("%Y%m%d%H%M"));
            if self.files.get(&key).await?.is_none() {
                self.files.put(&key, serde_json::to_vec(&Later { at, job: Job::Bill(run) })?).await?;
            }
        }
        Ok(())
    }

    /// Does a job. When time runs short, what is left is queued as a new one.
    pub async fn run(&self, job: Job, time: Option<Duration>) -> Result<()> {
        self.work_on(job, time.map(|t| Instant::now() + t)).await?;
        self.publish().await;
        Ok(())
    }

    /// The hourly work. Only one server does it for a database at a time, and another one leaves it out.
    async fn hourly(&self, deadline: Option<Instant>) -> Result<()> {
        let key = lock_key(HOURLY);
        // The connection is quiet for as long as the work takes.
        let Some(held_by) = jobs::hold(&self.pool, key).await? else {
            tracing::info!("the hourly work is being done by another server");
            return Ok(());
        };
        let done = Box::pin(self.daily(deadline)).await;
        let free = let_go(held_by, key).await;
        done?;
        Ok(free?)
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

    /// The work of one job. It is on the heap, so whoever waits for a job does not carry the largest of all on the stack.
    fn work_on(&self, job: Job, deadline: Option<Instant>) -> Step<'_> {
        match job {
            // In a copy of the demo nothing is sent, nobody is reminded and nothing outside is asked.
            Job::Route | Job::Send | Job::Word(_) | Job::Remind | Job::Sender(_) if self.place.is_some() => Box::pin(async { Ok(()) }),
            Job::Check(id) => Box::pin(imports::check(self, id)),
            Job::Load(id) => Box::pin(async move { self.or_later(job, imports::load(self, id, deadline).await?).await }),
            Job::Export(id) => Box::pin(async move { self.or_later(job, jobs::export(self, id).await?).await }),
            Job::Turn(id) => Box::pin(turn::run(self, id)),
            Job::Follow => Box::pin(self.follow()),
            Job::MemberCode(id) => Box::pin(developer::oauth::send_code(self, id)),
            Job::MemberRefused(id, what) => Box::pin(developer::oauth::note_refused(self, id, what)),
            Job::Memberships => Box::pin(async move { self.or_later(job, memberships::settle::run(self, Utc::now(), deadline).await?).await }),
            Job::PriceIncrease(id) => Box::pin(async move { self.or_later(job, jobs::increase(self, id, deadline).await?).await }),
            Job::Tidy => Box::pin(self.hourly(deadline)),
            Job::Route => Box::pin(routing::route(self)),
            Job::Send => Box::pin(async move {
                routing::send(self).await?;
                connected::command::due(self).await
            }),
            Job::Word(id) => Box::pin(routing::take_word(self, id)),
            Job::Remind => Box::pin(messages::remind::run(self)),
            Job::Sender(id) => Box::pin(routing::check_sender(self, id)),
            Job::Preview(id) => Box::pin(async move {
                billing::runs::preview(self, id).await?;
                billing::by_itself::worked_out(self, id).await
            }),
            Job::Bill(id) => Box::pin(async move {
                match billing::runs::next_try(self, id, deadline).await {
                    billing::runs::Pass::Through => {
                        billing::missed::look_after(self, id).await;
                        Ok(())
                    }
                    billing::runs::Pass::Late => self.queue(job).await,
                    billing::runs::Pass::Again(at) => self.bill_later(id, at).await,
                }
            }),
            Job::Heard(id) => Box::pin(async move { self.or_later(job, billing::payments::heard_file(self, id, deadline).await?).await }),
            Job::Carried(id) => Box::pin(connected::command::answered(self, id)),
            Job::Prove(id) => Box::pin(async move { self.or_later(job, moving_payments::proving::go_on(self, id, deadline).await?).await }),
            Job::Schedule => Box::pin(self.keep_schedule(deadline)),
            Job::Keep => Box::pin(keeping::sweep(self)),
            Job::Signatures => Box::pin(async move { self.or_later(job, signature_rules::run(self, deadline).await?).await }),
            Job::Long(id) => Box::pin(long_jobs::run(self, id, deadline)),
        }
    }

    /// Queues the job again when it ran out of time.
    async fn or_later(&self, job: Job, done: bool) -> Result<()> {
        if !done {
            self.queue(job).await?;
        }
        Ok(())
    }

    /// Everything that is looked after regularly, one after the other. What goes wrong with one is no
    /// reason to leave the rest out: a paper that cannot be deleted holds up no bill.
    async fn daily(&self, deadline: Option<Instant>) -> Result<()> {
        let billing = async {
            billing::daily(self).await;
            billing::nightly(self).await;
            Ok::<_, Error>(())
        };
        // A server with many teams has no shorter clock for what others are waited for.
        let follow = async { if self.team.is_some() { self.follow().await } else { Ok(()) } };
        let steps: [Step<'_>; 14] = [
            Box::pin(tidy(self)),
            Box::pin(messages::setup::note_address(self)),
            Box::pin(follow),
            self.work_on(Job::Memberships, deadline),
            Box::pin(billing),
            self.work_on(Job::Schedule, deadline),
            self.work_on(Job::Keep, deadline),
            Box::pin(seal::run(self)),
            self.work_on(Job::Signatures, deadline),
            Box::pin(async {
                self.work_on(Job::Remind, deadline).await?;
                self.work_on(Job::Route, deadline).await
            }),
            Box::pin(connected::command::due(self)),
            Box::pin(developer::tidy(&self.pool)),
            Box::pin(async {
                let seen = billing::runs::see_still(self).await;
                watch::look(self).await;
                seen
            }),
            Box::pin(setup::keep(self)),
        ];
        let mut done = Ok(());
        for step in steps {
            if let Err(e) = step.await {
                tracing::error!(error = %e, "a part of the regular work did not end");
                done = done.and(Err(e));
            }
        }
        done
    }

    /// Billing runs, switches, price increases and exports nobody is at, and what others are waited for: pages payers have open, deliveries of other systems, card readers, and the look at stored cards.
    async fn follow(&self) -> Result<()> {
        if let Err(e) = Box::pin(billing::runs::carry_on(self)).await {
            tracing::error!(error = %e, "billing runs could not be carried on");
        }
        if let Err(e) = Box::pin(billing::by_itself::look(self)).await {
            tracing::error!(error = %e, "the billing that starts by itself could not be looked at");
        }
        if let Err(e) = Box::pin(jobs::take_up(self, false)).await {
            tracing::error!(error = %e, "price increases and exports that stood still could not be begun again");
        }
        if let Err(e) = Box::pin(billing::pay_links::follow(self)).await {
            tracing::error!(error = %e, "could not follow the pages payers have open");
        }
        if let Err(e) = Box::pin(again::take_up(self, false)).await {
            tracing::error!(error = %e, "switches that stood still could not be begun again");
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
        if let Err(e) = Box::pin(signature_rules::run(self, Some(Instant::now() + Duration::from_secs(50)))).await {
            tracing::error!(error = %e, "could not count who has to sign");
        }
        if let Err(e) = long_jobs::carry_on(self).await {
            tracing::error!(error = %e, "work somebody waits for could not be carried on");
        }
        let fed = Box::pin(feeds::look(self)).await;
        if let Err(e) = Box::pin(billing::payments::follow_readers(self)).await {
            tracing::error!(error = %e, "could not ask the card readers");
        }
        if let Err(e) = Box::pin(moving_payments::proving::carry_on(self)).await {
            tracing::error!(error = %e, "looking up the stored cards could not be carried on");
        }
        fed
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
    app.files.clear_unfinished().await?;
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
        "SELECT id, object_key FROM platform.export WHERE file_removed_at IS NULL AND object_key IS NOT NULL AND coalesce(finished_at, created_at) < now() - interval '1 day'",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, key) in old {
        app.files.remove(&key).await?;
        sqlx::query("UPDATE platform.export SET file_removed_at = now() WHERE id = $1").bind(id).execute(&app.pool).await?;
    }
    long_jobs::tidy(app).await?;
    for sql in [
        "DELETE FROM platform.request_key WHERE expires_at < now()",
        "DELETE FROM platform.sign_in_link WHERE expires_at < now() - interval '7 days'",
        "DELETE FROM platform.staff_session WHERE expires_at < now() - interval '7 days'",
        "DELETE FROM platform.sign_in_attempt WHERE expires_at < now() - interval '1 day'",
        "DELETE FROM platform.outbox_event WHERE published_at < now() - interval '30 days'",
        // The export says itself that it failed. A price increase keeps its row until a person goes on with it.
        "DELETE FROM platform.job_try WHERE kind = 'export' AND given_up_at < now() - interval '1 day'",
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

/// Put together from small parts: one long chain of routes would take more stack than a thread has.
fn api() -> OpenApiRouter<App> {
    let parts = [
        staff_routes,
        people_routes,
        membership_routes,
        import_routes,
        moving_routes,
        turn_routes,
        export_routes,
        content_routes,
        desk_routes,
        access_routes,
        sale_routes,
        document_routes,
        signing_routes,
        message_routes,
        webhook_routes,
        billing_routes,
        account_routes,
        ledger_routes,
        schedule::routes,
    ];
    developer::routes(parts.into_iter().fold(OpenApiRouter::with_openapi(Api::openapi()), |api, part| api.merge(part())))
}

fn staff_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(health))
        .routes(routes!(ready::read))
        .routes(routes!(signin::options))
        .routes(routes!(signin::current, signin::sign_in, signin::sign_out))
        .routes(routes!(signin::begin))
        .routes(routes!(signin::come_back))
        .routes(routes!(signin::lock))
        .routes(routes!(signin::profile))
        .routes(routes!(signin::end))
        .routes(routes!(staff_passkeys::ask))
        .routes(routes!(staff_passkeys::add).layer(DefaultBodyLimit::max(passkeys::MOST_BYTES)))
        .routes(routes!(staff_passkeys::prove).layer(DefaultBodyLimit::max(passkeys::MOST_BYTES)))
        .routes(routes!(staff_passkeys::remove_own))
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
        .routes(routes!(views::list, views::add))
        .routes(routes!(views::change, views::remove))
        .routes(routes!(bulk::list))
        .routes(routes!(bulk::create))
        .routes(routes!(list_export::create))
        .routes(routes!(long_jobs::list))
        .routes(routes!(long_jobs::read, long_jobs::remove))
        .routes(routes!(long_jobs::file))
        .routes(routes!(long_jobs::link))
        .routes(routes!(long_jobs::problems))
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
        .routes(routes!(staff::invite_again))
        .routes(routes!(staff_passkeys::list))
        .routes(routes!(staff_passkeys::list_waiting))
        .routes(routes!(staff_passkeys::allow))
        .routes(routes!(staff_passkeys::remove))
        .routes(routes!(staff::roles, staff::add_role))
        .routes(routes!(staff::change_role, staff::remove_role))
        .routes(routes!(staff::role_directory))
        .routes(routes!(keys::list, keys::make))
        .routes(routes!(keys::permissions))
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
        .routes(routes!(regions::list, regions::add))
        .routes(routes!(regions::update, regions::remove))
        .routes(routes!(regions::look))
        .routes(routes!(regions::find))
        .routes(routes!(club_sets::list, club_sets::add))
        .routes(routes!(club_sets::update, club_sets::remove))
        .routes(routes!(help::read, help::let_in, help::end))
}

fn people_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(plans::clubs, plans::add_club))
        .routes(routes!(club_page::read, club_page::update))
        .routes(routes!(plans::plans))
        .routes(routes!(people::find, people::create))
        .routes(routes!(people::read, people::update))
        .routes(routes!(people::add_note))
        .routes(routes!(adults::say))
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
}

fn membership_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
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
        .routes(routes!(memberships::freezing::ways))
        .routes(routes!(memberships::exceptions::list))
        .routes(routes!(memberships::exceptions::answer))
        .routes(routes!(memberships::terms::for_sale))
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
}

fn import_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(imports::list, imports::create))
        .routes(routes!(imports::template))
        .routes(routes!(imports::read))
        .routes(routes!(imports::start_check))
        .routes(routes!(imports::start_load))
        .routes(routes!(imports::nobody_shares))
        .routes(routes!(imports::never_billed))
        .routes(routes!(balances::list))
        .routes(routes!(balances::decide))
        .routes(routes!(imports::twice::settle))
        .routes(routes!(mapping::read, mapping::save))
        .routes(routes!(mapping::attempt))
        .routes(routes!(mapping::file))
        .routes(routes!(imports::problems))
        .routes(routes!(imports::problems_file))
}

fn moving_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(owner::list))
        .routes(routes!(feeds::list))
        .routes(routes!(feeds::save))
        .routes(routes!(feeds::deliveries))
        .routes(routes!(feeds::next))
        .routes(routes!(feeds::new_key))
        .routes(routes!(connected::clubs::read, connected::clubs::save))
        .routes(routes!(connected::clubs::connect))
        .routes(routes!(connected::setting::read, connected::setting::save))
        .routes(routes!(connected::command::list))
        .routes(routes!(connected::command::one))
        .routes(routes!(connected::command::told))
        .routes(routes!(connected::command::settle))
        .routes(routes!(connected::rehearsal::list))
        .routes(routes!(connected::rehearsal::look))
        .routes(routes!(connections::list))
        .routes(routes!(connections::save, connections::act, connections::remove))
        .routes(routes!(connections::address, connections::fix_address))
        .routes(routes!(connectors::list))
        .routes(routes!(connectors::connected))
        .routes(routes!(connectors::get, connectors::save, connectors::act, connectors::remove))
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
}

fn turn_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(turn::freeze))
        .routes(routes!(turn::who))
        .routes(routes!(turn::start))
        .routes(routes!(turn::stop))
        .routes(routes!(turn::back))
        .routes(routes!(again::go_on))
        .routes(routes!(turn::payers))
        .routes(routes!(turn::payers_file))
        .routes(routes!(turn::off))
        .routes(routes!(turn::confirm))
        .routes(routes!(turn::unbilled_now, turn::who_billed))
        .routes(routes!(turn::last_charge))
        .routes(routes!(shares::list))
        .routes(routes!(payers::list, payers::harbor_is_right))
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
}

fn export_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(export::create))
        .routes(routes!(export::read))
        .routes(routes!(export::download))
        .routes(routes!(export::link))
        .routes(routes!(overview::audit_log))
        .routes(routes!(updates::read, updates::start))
        .routes(routes!(setup::read))
        .routes(routes!(setup::ask))
        .routes(routes!(setup::leave))
}

fn content_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(content::list_kinds))
        .routes(routes!(content::list_items, content::add))
        .routes(routes!(content::page_records))
        .routes(routes!(content::mark_records))
        .routes(routes!(content::page_prices))
        .routes(routes!(content::mark_prices))
        .routes(routes!(content::product_prices))
        .routes(routes!(content::page_rules))
        .routes(routes!(content::mark_rules))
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
        .routes(routes!(content::differences))
        .routes(routes!(content::see_difference))
        .routes(routes!(content::calendar))
        .routes(routes!(content::releases, content::add_release))
        .routes(routes!(content::read_release, content::change_release))
        .routes(routes!(content::publish_release))
        .routes(routes!(content::new_member_prices))
        .routes(routes!(content::read_new_member_prices_step))
        .routes(routes!(content::publish_new_member_prices))
        .routes(routes!(content::images, content::add_image))
        .routes(routes!(content::change_image))
        .routes(routes!(content::finish_image))
        .routes(routes!(content::read_image))
        .routes(routes!(content::list_published))
        .routes(routes!(content::read_published))
        .routes(routes!(content::published_image))
}

fn billing_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(billing::overview::read))
        .routes(routes!(billing::overview::clubs))
        .routes(routes!(billing::overview::page))
        .routes(routes!(billing::overview::marks))
        .routes(routes!(billing::runs::list, billing::runs::create))
        .routes(routes!(billing::runs::read, billing::runs::act))
        .routes(routes!(billing::runs::items))
        .routes(routes!(billing::check::read))
        .routes(routes!(billing::missed::list))
        .routes(routes!(billing::missed::bill))
        .routes(routes!(billing::missed::let_go))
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
        .routes(routes!(billing::payment_find::page))
        .routes(routes!(billing::payment_find::marks))
        .routes(routes!(billing::invoices::read))
        .routes(routes!(billing::invoices::credit))
        .routes(routes!(billing::places::keep))
        .routes(routes!(billing::invoices::installments))
        .routes(routes!(billing::payments::find, billing::payments::take))
        .routes(routes!(billing::payments::read))
        .routes(routes!(billing::payments::ask_again))
        .routes(routes!(billing::payments::looked))
        .routes(routes!(billing::payments::keep_credit))
        .routes(routes!(billing::payments::refund))
}

fn account_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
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
        .routes(routes!(billing::accounts::look_at_card))
        .routes(routes!(billing::accounts::companies))
        .routes(routes!(billing::accounts::company_billing))
        .routes(routes!(billing::shares::read))
        .routes(routes!(billing::shares::split))
        .routes(routes!(billing::shares::preview))
        .routes(routes!(billing::shares::change))
        .routes(routes!(billing::shares::end))
        .routes(routes!(billing::fees::waive))
        .routes(routes!(billing::fees::bill))
}

fn ledger_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(billing::matching::read))
        .routes(routes!(billing::matching::payout))
        .routes(routes!(billing::matching::settle_line))
        .routes(routes!(billing::shared_payouts::list))
        .routes(routes!(billing::shared_payouts::give_to))
        .routes(routes!(billing::shared_payouts::fee))
        .routes(routes!(billing::matching::deposit))
        .routes(routes!(billing::matching::whose))
        .routes(routes!(billing::ledger::read))
        .routes(routes!(billing::ledger::journal))
        .routes(routes!(billing::ledger::journal_file))
        .routes(routes!(billing::settings::read, billing::settings::update, billing::settings::set_part))
        .routes(routes!(billing::by_itself::read, billing::by_itself::set, billing::by_itself::act))
        .routes(routes!(billing::by_itself::many::look))
        .routes(routes!(billing::by_itself::many::set))
        .routes(routes!(billing::slips::confirm))
        .routes(routes!(billing::slips::answer))
        .routes(routes!(billing::refusals::to_go_on, billing::refusals::works_again))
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

fn desk_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(desk::scan))
        .routes(routes!(check_in_screens::read, check_in_screens::save))
        .routes(routes!(check_in_screens::follow))
        .routes(routes!(members_look::read, members_look::save))
        .routes(routes!(members_look::try_color))
        .routes(routes!(members_look::follow))
        .routes(routes!(schedule::coach_card::read, schedule::coach_card::save))
        .routes(routes!(scan_screen::setup))
        .routes(routes!(scan_screen::logo))
        .routes(routes!(scan_screen::scan))
        .routes(routes!(scan_screen::since))
        .routes(routes!(scan_screen::photo))
        .routes(routes!(desk::find))
        .routes(routes!(desk::read_card))
        .routes(routes!(desk::entries, desk::record_entry))
        .routes(routes!(entry_find::page))
        .routes(routes!(entry_find::marks))
        .routes(routes!(desk::readings))
        .routes(routes!(desk::undo_entry))
        .routes(routes!(desk::guests, desk::add_guest))
        .routes(routes!(desk::cancel_guest))
        .routes(routes!(desk::note_done))
        .routes(routes!(floor::floor))
        .routes(routes!(memberships::on_offer::list))
        .routes(routes!(floor::take))
        .routes(routes!(floor::leave))
        .routes(routes!(floor::lend))
        .routes(routes!(floor::take_loan_back))
        .routes(routes!(sales::charge))
        .routes(routes!(desk::photo, desk::set_photo))
        .routes(routes!(desk::read_photo_choice, desk::save_photo_choice))
}

fn access_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(access::entry_code))
        .routes(routes!(access::cards, access::add_card))
        .routes(routes!(access::end_card))
        .routes(routes!(access::read_rule, access::save_rule))
        .routes(routes!(access::plan_access))
        .routes(routes!(access::save_plan_access))
        .routes(routes!(access::points, access::add_point))
        .routes(routes!(access::close_point))
        .routes(routes!(machines::list, machines::add))
        .routes(routes!(machines::code))
        .routes(routes!(machines::switch_off))
        .routes(routes!(machines::pair))
        .routes(routes!(machines::check))
        .routes(routes!(machines::entries))
        .routes(routes!(machines::allow_list))
        .routes(routes!(machines::report))
}

fn sale_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(stock::list, stock::add))
        .routes(routes!(stock_find::page))
        .routes(routes!(stock_find::marks))
        .routes(routes!(stock::update))
        .routes(routes!(stock::retire))
        .routes(routes!(stock::movements, stock::add_movement))
        .routes(routes!(sales::methods, sales::choose_methods))
        .routes(routes!(sales::sell, sales::list))
        .routes(routes!(sale_find::page))
        .routes(routes!(sale_find::marks))
        .routes(routes!(sales::ended))
        .routes(routes!(sales::take_back))
        .routes(routes!(sales::take_payment))
        .routes(routes!(sales::read))
        .routes(routes!(sales::drawers, sales::open_one))
        .routes(routes!(sales::count))
}

fn document_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(documents::templates, documents::add_template))
        .routes(routes!(documents::template))
        .routes(routes!(documents::save_draft))
        .routes(routes!(documents::publish_effect, texts::publish))
        .routes(routes!(texts::call_off))
        .routes(routes!(texts::ask))
        .routes(routes!(texts::answer))
        .routes(routes!(texts::approval, texts::save_approval))
        .routes(routes!(documents::retire_template))
        .routes(routes!(documents::requirements, documents::add_requirement))
        .routes(routes!(documents::end_requirement))
        .routes(routes!(documents::unsigned))
        .routes(routes!(signature_rules::add))
        .routes(routes!(signature_rules::page))
        .routes(routes!(signature_rules::marks))
        .routes(routes!(signature_rules::one, signature_rules::change))
        .routes(routes!(signature_rules::publish))
        .routes(routes!(signature_rules::history))
        .routes(routes!(signature_rules::people))
        .routes(routes!(signature_rules::find_texts))
        .routes(routes!(documents::papers))
        .routes(routes!(documents::file))
        .routes(routes!(documents::health_answers))
        .routes(routes!(documents::attach))
        .routes(routes!(documents::attachment))
        .routes(routes!(documents::detach))
        .routes(routes!(documents::letter_rules, documents::add_letter_rule))
        .routes(routes!(documents::end_letter_rule))
        .routes(routes!(documents::event_types))
}

fn signing_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(signing::make_link))
        .routes(routes!(signing::read_rule, signing::save_rule))
        .routes(routes!(signing::open, signing::sign))
        .routes(routes!(signing::copy))
        .routes(routes!(signing::send_code))
        .routes(routes!(signing::check_code))
        .routes(routes!(signing::agree))
        .routes(routes!(keeping::prove))
        .routes(routes!(keeping::take_back))
        .routes(routes!(keeping::before))
        .routes(routes!(keeping::rules, keeping::save_rule))
        .routes(routes!(keeping::place_hold))
        .routes(routes!(keeping::end_hold))
        .routes(routes!(keeping::forget))
        .routes(routes!(keeping::agree))
        .routes(routes!(keeping::stop))
        .routes(routes!(keeping::export))
        .routes(routes!(seal::read))
}

fn message_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(messages::adapters, messages::add_adapter))
        .routes(routes!(messages::change_adapter))
        .routes(routes!(messages::approve_links))
        .routes(routes!(messages::setup::word).layer(DefaultBodyLimit::max(messages::setup::MAX_WORD)))
        .routes(routes!(messages::setup::read_check, messages::setup::check))
        .routes(routes!(messages::setup::read, messages::setup::save))
        .routes(routes!(messages::setup::read_rule, messages::setup::save_rule))
        .routes(routes!(messages::prices::waiting, messages::prices::answer))
        .routes(routes!(messages::setup::person_language, messages::setup::save_person_language))
        .routes(routes!(messages::setup::own_language, messages::setup::save_own_language))
        .routes(routes!(messages::setup::stops))
        .routes(routes!(messages::setup::lift))
        .routes(routes!(messages::setup::read_stop, messages::setup::stop_news))
        .routes(routes!(messages::editor::list, messages::editor::add))
        .routes(routes!(messages::editor::save))
        .routes(routes!(messages::editor::end))
        .routes(routes!(messages::editor::read))
        .routes(routes!(messages::editor::save_draft))
        .routes(routes!(messages::editor::publish))
        .routes(routes!(messages::editor::back))
        .routes(routes!(messages::editor::call_off))
        .routes(routes!(messages::editor::preview))
        .routes(routes!(messages::editor::test))
        .routes(routes!(messages::consents, messages::add_consent))
        .routes(routes!(messages::list))
}

fn webhook_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(webhooks::list, webhooks::add))
        .routes(routes!(webhooks::read, webhooks::change))
        .routes(routes!(webhooks::new_secret))
        .routes(routes!(webhooks::test))
        .routes(routes!(webhooks::deliveries))
        .routes(routes!(webhooks::delivery))
        .routes(routes!(webhooks::resend))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    described().1
}

/// The routes and their description, which says where a key is needed.
fn described() -> (Router<App>, utoipa::openapi::OpenApi) {
    let (routes, spec) = api().split_for_parts();
    let mut spec = developer::describe::finish(spec);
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
    (routes, developer::describe::finish(spec))
}

/// Whether Harbor and its database answer.
#[utoipa::path(get, path = "/v1/health", tag = "Health", security(()), responses((status = 200, body = Health)))]
async fn health(State(app): State<App>) -> Result<axum::Json<Health>> {
    sqlx::query("SELECT 1").execute(&app.pool).await?;
    Ok(axum::Json(Health { version: crate::version() }))
}

#[derive(Serialize, utoipa::ToSchema)]
struct Health {
    version: String,
}

pub fn router(app: App) -> Router {
    router_with(app, Arc::new(developer::mine::Mine))
}

/// The same, with what answers for classes, prices and bills on a club's own site.
pub fn router_with(app: App, parts: parts::Shared) -> Router {
    let calls = app.may_call.clone();
    dress(all(app, parts), &calls)
}

/// The routes without what stands before them on every server. For tests of what is closed there.
pub fn behind(app: App, parts: parts::Shared) -> Router {
    all(app, parts).layer(kept_nowhere())
}

fn kept_nowhere() -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::if_not_present(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
}

fn all(app: App, parts: parts::Shared) -> Router {
    on(routes(), app.clone())
        .layer(axum::middleware::from_fn_with_state(app, developer::door::stand))
        .layer(axum::Extension(parts))
        .layer(axum::Extension(ready::Last::default()))
}

/// Every route, before it is said which database they work on. Each request has to carry its [`App`] as an extension too.
pub(crate) fn routes() -> Router<App> {
    // Describing them all is slow, and each test asks for a router with every request.
    static ONCE: std::sync::LazyLock<Router<App>> = std::sync::LazyLock::new(all_routes);
    ONCE.clone()
}

/// Every address below `/v1` that no route has.
pub(crate) const NOBODYS: &str = "/v1/{*rest}";

fn all_routes() -> Router<App> {
    let (routes, spec) = described();
    developer::pages(routes, Arc::new(spec))
        // Only a local server takes files itself. With a bucket the browser sends them there.
        .route("/v1/imports/{id}/files/{n}", axum::routing::put(imports::receive).layer(DefaultBodyLimit::max(imports::MAX_BYTES)))
        .route("/v1/content/images/{id}/file", axum::routing::put(content::receive_image).layer(DefaultBodyLimit::max(content::MAX_IMAGE)))
        // Called by payment providers, who sign what they send.
        .route("/v1/payments/notices/{id}", axum::routing::post(billing::payments::notice).layer(DefaultBodyLimit::max(256 * 1024)))
        .route(NOBODYS, axum::routing::any(|| async { crate::error::Error::not_found("page") }))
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

/// What stands before every server, and what every answer carries, whoever gives it.
pub(crate) fn dress(routes: Router, may_call: &[String]) -> Router {
    let calls = may_call.iter().map(|a| format!(" {a}")).collect::<String>();
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'{calls}; \
         manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    let policy = HeaderValue::from_str(&policy).unwrap_or(HeaderValue::from_static("default-src 'self'"));
    let version = HeaderValue::from_str(&crate::version()).ok();
    let fixed = |name, value| SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value));
    // Around the whole router: a route adds the methods it has to an answer after everything that is laid on it.
    Router::new()
        .fallback_service(routes)
        .layer(axum::middleware::from_fn(developer::open::stand))
        .layer(kept_nowhere())
        // The sign-in pages of members set their own, stricter one.
        .layer(SetResponseHeaderLayer::if_not_present(header::CONTENT_SECURITY_POLICY, policy))
        .layer(fixed(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(fixed(header::REFERRER_POLICY, "same-origin"))
        // The desk takes photos and reads codes. No page of somebody else that stands in one of ours may.
        .layer(fixed(header::HeaderName::from_static("permissions-policy"), "camera=(self), geolocation=(), microphone=(), usb=()"))
        .layer(fixed(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000"))
        .layer(fixed(header::HeaderName::from_static("cross-origin-opener-policy"), "same-origin"))
        .layer(axum::middleware::from_fn(move |request: Request, next: Next| says_version(version.clone(), request, next)))
        .layer(CompressionLayer::new())
}

/// Says to the app which release answers. Not where other websites and their caches read, and not where nothing is
/// found: a route that is switched off must not differ from an address Harbor does not have.
async fn says_version(version: Option<HeaderValue>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let ours = path.starts_with("/v1/") && !["public", "published", "me", "oauth"].contains(&path[4..].split('/').next().unwrap_or_default());
    let mut answer = next.run(request).await;
    if let Some(version) = version.filter(|_| ours && answer.status() != StatusCode::NOT_FOUND) {
        answer.headers_mut().insert("x-harbor-version", version);
    }
    answer
}
