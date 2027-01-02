//! Setting Harbor up, step by step. Whether a step is done is worked out from what is true now.
//! Only that somebody left one for later is written down.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::{App, Work};
use crate::auth::Caller;
use crate::billing::provider::{PRETEND, refused};
use crate::change::audit;
use crate::error::{Error, Problem, Result, Sent};
use crate::messages::domains::{self, SendingDomain};

/// Written by the updater function, which is the only one that can ask AWS and see this install from outside.
const FOUND: &str = "updates/install.json";
/// One name for every ask, so that pressing twice asks once.
const LOOK: &str = "updates/requests/look.json";
/// The function looks every hour. After this long it is not looking any more.
const STALE: TimeDelta = TimeDelta::hours(3);
const HOUR: TimeDelta = TimeDelta::hours(1);

/// Every step, in the order to do them: the AWS account, the people, the club, the front desk.
const STEPS: [&str; 16] = [
    "address",
    "alarms",
    "backups",
    "password",
    "administrator",
    "sign_in",
    "club",
    "plans",
    "data",
    "payments",
    "test_payment",
    "billing",
    "doors",
    "pay_ways",
    "papers",
    "messages",
];

/// These stay on the first page until they are done, also when they are left for later.
const STAY: [&str; 2] = ["administrator", "alarms"];

#[derive(Serialize, ToSchema)]
pub struct SetupStep {
    /// Such as `address` or `club`.
    pub code: String,
    /// `done`, `todo`, `waiting` for somebody or something, `wrong`, `unknown`, or `not_yet` when this Harbor cannot do it yet.
    pub state: String,
    /// The part of the step to go on with, where it has more than one.
    pub part: Option<String>,
    /// What was found.
    pub found: String,
    /// How to go on, or how to mend it.
    pub mend: Option<String>,
    /// How long it takes, where that is known.
    pub takes: Option<String>,
    /// What to do when it does not come.
    pub otherwise: Option<String>,
    /// Whether it has waited longer than it usually takes.
    pub late: bool,
    /// What has to be put in somewhere else, letter by letter.
    pub copy: Vec<SetupCopy>,
    /// Who can do it.
    pub who: String,
    /// Whether you may do it yourself.
    pub may: bool,
    /// Somebody left it for later.
    pub later: Option<SetupLater>,
    /// Whether the first page still speaks of it.
    pub on_today: bool,
}

#[derive(Serialize, ToSchema)]
pub struct SetupCopy {
    pub name: String,
    pub value: String,
}

#[derive(Serialize, ToSchema)]
pub struct SetupLater {
    pub by: Option<String>,
    pub at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct Setup {
    pub steps: Vec<SetupStep>,
    /// The first step that is neither done nor left for later.
    pub next: Option<String>,
    /// When the address, the alarms and the backups were last looked at. Only an install on AWS does.
    pub checked_at: Option<DateTime<Utc>>,
    /// Whether you can ask for another look at them.
    pub can_look: bool,
}

/// What a check found.
struct Seen {
    state: &'static str,
    part: Option<&'static str>,
    found: String,
    mend: Option<String>,
    takes: Option<&'static str>,
    otherwise: Option<&'static str>,
    late: bool,
    copy: Vec<SetupCopy>,
}

fn seen(state: &'static str, found: impl Into<String>, mend: impl Into<String>) -> Seen {
    Seen { state, part: None, found: found.into(), mend: Some(mend.into()).filter(|m| !m.is_empty()), takes: None, otherwise: None, late: false, copy: vec![] }
}

impl Seen {
    fn part(self, part: &'static str) -> Self {
        Self { part: Some(part), ..self }
    }

    fn takes(self, takes: &'static str) -> Self {
        Self { takes: Some(takes), ..self }
    }

    fn otherwise(self, otherwise: &'static str) -> Self {
        Self { otherwise: Some(otherwise), ..self }
    }

    /// Late when it has been so since before the time it usually takes.
    fn since(self, since: Option<DateTime<Utc>>, usually: TimeDelta) -> Self {
        Self { late: since.is_some_and(|at| at < Utc::now() - usually), ..self }
    }

    fn copy(mut self, name: &str, value: Option<&String>) -> Self {
        self.copy.extend(value.map(|v| SetupCopy { name: name.into(), value: v.clone() }));
        self
    }
}

#[derive(Default, Deserialize)]
struct Install {
    checked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    address: Address,
    #[serde(default)]
    alarms: Alarms,
    #[serde(default)]
    backups: Backups,
}

#[derive(Default, Deserialize)]
struct Address {
    host: Option<String>,
    #[serde(default)]
    answers: bool,
    certificate_until: Option<DateTime<Utc>>,
    problem: Option<String>,
    /// Where the record of the address has to point, when somebody else keeps the domain.
    target: Option<String>,
    since: Option<DateTime<Utc>>,
}

#[derive(Default, Deserialize)]
struct Alarms {
    confirmed: Option<i64>,
    waiting: Option<i64>,
    topic: Option<String>,
    since: Option<DateTime<Utc>>,
}

#[derive(Default, Deserialize)]
struct Backups {
    newest: Option<DateTime<Utc>>,
    days: Option<i64>,
    problem: Option<String>,
    since: Option<DateTime<Utc>>,
}

/// The page writes it as its reader is used to.
fn day(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d").to_string()
}

fn address(a: &Address, now: DateTime<Utc>) -> Seen {
    let Some(host) = &a.host else { return not_known("the address") };
    if a.answers {
        return match a.certificate_until {
            Some(until) if until < now + TimeDelta::days(14) => seen(
                "wrong",
                format!("Harbor answers at {host}, but its certificate runs out on {}.", day(until)),
                "AWS renews a certificate by itself as long as its CNAME record is there. Open Certificate Manager in us-east-1, and put back the record it shows.",
            ),
            Some(until) => seen("done", format!("Harbor answers at {host}. Its certificate is good until {}.", day(until)), ""),
            None => seen("done", format!("Harbor answers at {host}."), ""),
        };
    }
    let why = a.problem.clone().unwrap_or_default();
    let low = why.to_lowercase();
    let record = |s: Seen| match &a.target {
        Some(_) => s.copy("Name", Some(host)).copy("Value", a.target.as_ref()),
        None => s,
    };
    if ["not known", "nodename", "name resolution", "no address"].iter().any(|w| low.contains(w)) {
        let (state, how) = match a.target {
            Some(_) => ("todo", "Add this CNAME record where your domain is managed."),
            None => ("waiting", "AWS writes the record for you. Look whether the stack in CloudFormation is complete."),
        };
        return record(seen(state, format!("{host} does not point to Harbor yet."), how))
        .since(a.since, HOUR)
        .takes("Usually a few minutes. Some providers need up to a day.")
        .otherwise("Compare the name and the value of the record letter by letter. Some providers add your domain to the name by themselves, and then it is there twice.");
    }
    if low.contains("certificate") {
        let how = if a.target.is_some() { "Point the CNAME record of your address here." } else { "Look whether the stack in CloudFormation is complete." };
        return record(seen("wrong", format!("{host} answers with a certificate for another name."), how));
    }
    seen(
        "wrong",
        format!("Harbor does not answer at {host}. {why}").trim().to_string(),
        "Look at the record of your address, and whether the stack in CloudFormation is complete.",
    )
}

fn alarms(a: &Alarms) -> Seen {
    let topic = a.topic.as_ref();
    match (a.confirmed, a.waiting) {
        (Some(n), _) if n > 0 => seen("done", if n == 1 { "Alarms reach one address.".into() } else { format!("Alarms reach {n} addresses.") }, ""),
        (Some(_), Some(w)) if w > 0 => seen(
            "waiting",
            "AWS waits for somebody to confirm the email address. Until then no alarm reaches anybody.",
            "Open the email \"AWS Notification - Subscription Confirmation\" and follow its link.",
        )
        .since(a.since, HOUR)
        .takes("The email comes within minutes. Its link is good for two days, and then AWS forgets the address.")
        .otherwise("Look in the spam folder. After two days, open this topic in Amazon SNS and create a new subscription with the protocol Email.")
        .copy("Topic", topic),
        (Some(_), _) => seen(
            "wrong",
            "No email address gets the alarms.",
            "Open this topic in Amazon SNS and create a subscription with the protocol Email. Then follow the link in the email.",
        )
        .copy("Topic", topic),
        _ => seen(
            "unknown",
            "Harbor could not ask AWS whether alarms reach anybody.",
            "In Amazon SNS, open the topic whose name ends in alerts. A subscription has to say Confirmed.",
        ),
    }
}

fn backups(b: &Backups, now: DateTime<Utc>) -> Seen {
    let look = "Open Amazon RDS, choose the database of this Harbor and look under Maintenance and backups.";
    match b.newest {
        _ if b.problem.is_some() || b.days.is_none() => seen("unknown", "Harbor could not ask AWS about the backups.", look),
        None => seen("waiting", "AWS has not reported a backup yet.", "There is nothing to do. AWS backs the database up all the time, by itself.")
            .since(b.since, HOUR)
            .takes("Usually minutes. AWS keeps the newest point to go back to about five minutes old.")
            .otherwise(look),
        Some(at) if at < now - TimeDelta::days(1) => seen("wrong", format!("The newest backup is from {}.", day(at)), look),
        Some(_) => seen("done", format!("You can go back to any minute of the last {} days.", b.days.unwrap_or_default()), ""),
    }
}

fn not_known(what: &str) -> Seen {
    seen("unknown", format!("Harbor has not looked at {what} lately."), "Harbor asks AWS now. The answer is here within two minutes.")
        .otherwise("Open the function whose name ends in updater in AWS Lambda, and read its latest log.")
}

async fn administrators(db: &mut PgConnection) -> Result<Seen> {
    let all: Vec<(String, bool, Option<String>, DateTime<Utc>, Option<String>, bool)> = sqlx::query_as(
        "SELECT u.name, u.last_sign_in_at IS NOT NULL, u.problem, COALESCE(u.invitation_sent_at, u.created_at), p.name, COALESCE(u.invitation_sent_at < now() - $1, false) FROM platform.administrator a JOIN platform.staff_user u ON u.id = a.id
         LEFT JOIN platform.sign_in_provider p ON p.id::text = u.invited_to WHERE NOT u.support ORDER BY u.created_at",
    )
    .bind(crate::staff::FIRST_PASSWORD_LASTS)
    .fetch_all(db)
    .await?;
    let names: Vec<&str> = all.iter().filter(|a| a.1).map(|a| a.0.as_str()).collect();
    if let [one, two, more @ ..] = &names[..] {
        let who = if more.is_empty() { format!("{one} and {two}") } else { format!("{one}, {two} and {} more", more.len()) };
        return Ok(seen("done", format!("{who} have signed in as administrators."), ""));
    }
    let lost = "Invite one more. If you lose your password and your phone, somebody else has to let you back in.";
    Ok(match all.iter().find(|a| !a.1) {
        Some((name, _, Some(problem), ..)) => {
            seen("wrong", format!("{name} has not signed in yet. {problem}"), "Under Staff, open their name and send the invitation again.").part("users")
        }
        Some((name, _, None, _, None, true)) => seen(
            "wrong",
            format!("{name} did not sign in within seven days, so the first password no longer works."),
            "Under Staff, open their name and send the invitation again.",
        )
        .part("users"),
        // Harbor sends no email to somebody who is invited to the company directory.
        Some((name, _, None, invited, Some(directory), _)) => seen(
            "waiting",
            format!("{name} has not signed in yet."),
            format!("Send them the address of this Harbor and ask them to sign in with {directory}. No email goes out for this."),
        )
        .part("users")
        .since(Some(*invited), TimeDelta::days(1))
        .otherwise("Look under Staff whether the email address is the one they have in the directory."),
        Some((name, _, None, invited, None, false)) => {
            seen("waiting", format!("{name} has not signed in yet."), "Ask for the invitation to be opened. It went out by email.")
                .part("users")
                .since(Some(*invited), TimeDelta::days(1))
                .otherwise("Look in the spam folder together. If it is not there, open their name under Staff and send it again.")
        }
        None => seen("todo", "You are the only administrator.", lost),
    })
}

async fn sign_in(db: &mut PgConnection) -> Result<Seen> {
    let all: Vec<(String, bool, bool, Option<String>)> = sqlx::query_as(
        "SELECT name, on_at IS NOT NULL, tried_at IS NOT NULL, problem FROM platform.sign_in_provider WHERE removed_at IS NULL ORDER BY on_at IS NULL, created_at DESC",
    )
    .fetch_all(&mut *db)
    .await?;
    let (only, back): (bool, Option<String>) = sqlx::query_as(
        "SELECT c.directory_only, (SELECT name FROM platform.staff_user WHERE id = c.emergency_id AND platform.needs_emergency()) FROM platform.sign_in_setting c",
    )
    .fetch_one(db)
    .await?;
    if let Some((name, on, _, Some(problem))) = all.iter().find(|p| p.3.is_some()) {
        let meantime = match (on, back) {
            (false, _) => "Nobody is locked out in the meantime.".into(),
            (true, Some(back)) => format!("Staff may be locked out until it works. {back} can come in without it and repair it."),
            (true, None) => "Whoever has a password can still sign in with it.".into(),
        };
        return Ok(seen("wrong", format!("{name}: {problem}"), format!("Correct it under Sign in. {meantime}")).part("ways"));
    }
    Ok(match all.first() {
        Some((name, true, ..)) if only => {
            let back = back.map(|b| format!(" {b} can come in without it if it does not work.")).unwrap_or_default();
            seen("done", format!("Staff sign in with {name} only.{back}"), "")
        }
        Some((name, true, ..)) => seen("done", format!("Staff can sign in with {name}."), ""),
        Some((name, false, true, _)) => {
            seen("todo", format!("{name} works, and is not on yet."), "Switch it on under Sign in. Passwords go on working.").part("ways")
        }
        Some((name, false, false, _)) => seen("waiting", format!("Nobody has tried {name} yet."), "Try it once yourself under Sign in.").part("ways"),
        None => seen(
            "todo",
            "Staff sign in with a password kept for Harbor alone.",
            "Connect the accounts they already have. Whoever leaves your organization then loses Harbor at once.",
        ),
    })
}

/// Clubs that are open, with what each one has of what a club needs.
#[derive(sqlx::FromRow)]
struct ClubNow {
    name: String,
    hours: bool,
    sells: bool,
    provider: Option<String>,
    real: bool,
    refused: bool,
    /// Another system charges the members.
    elsewhere: bool,
    /// Whether Harbor bills by itself. Nothing where nobody has decided.
    bills: Option<bool>,
    bill_day: Option<i32>,
    /// Harbor paused it, and not a person.
    stopped: bool,
    points: bool,
    pay_ways: bool,
    papers: bool,
    sends: bool,
}

/// What counts today. A record that was taken away does not.
const NOW: &str = "WITH now AS (SELECT * FROM (
    SELECT DISTINCT ON (item_id) item_id, kind, title, body, clubs, retires FROM catalog.standing_version
    WHERE kind IN ('club_details', 'plan', 'price', 'page') AND (starts_on IS NULL OR starts_on <= (SELECT max(platform.local(now(), zone_moments, zone_offsets)::date) FROM platform.club))
    ORDER BY item_id, starts_on DESC NULLS LAST, number DESC) v WHERE NOT retires)";

/// Plans and prices are read once for all clubs. Read again for each club, they take seconds at 250.
async fn clubs(db: &mut PgConnection) -> Result<Vec<ClubNow>> {
    let sql = format!(
        "{NOW}, hours AS MATERIALIZED (
           SELECT DISTINCT clubs FROM now WHERE kind = 'club_details' AND jsonb_typeof(body -> 'hours') = 'array' AND body -> 'hours' <> '[]'
         ), plan AS MATERIALIZED (
           SELECT item_id::text AS id, clubs FROM now WHERE kind = 'plan'
         ), price AS MATERIALIZED (
           SELECT body ->> 'product' AS plan, clubs, body -> 'amount' ->> 'currency' AS currency, (body ->> 'starts_on')::date AS starts_on, (body ->> 'ends_on')::date AS ends_on
           FROM now WHERE kind = 'price'
         ), offer AS MATERIALIZED (
           SELECT DISTINCT p.clubs AS plan_clubs, a.clubs, a.currency, a.starts_on, a.ends_on FROM plan p JOIN price a ON a.plan = p.id
         ) SELECT c.name,
           EXISTS (SELECT 1 FROM hours h WHERE h.clubs = '{{}}' OR c.id = ANY(h.clubs)) AS hours,
           EXISTS (SELECT 1 FROM offer o WHERE o.currency = c.currency::text AND (o.plan_clubs = '{{}}' OR c.id = ANY(o.plan_clubs)) AND (o.clubs = '{{}}' OR c.id = ANY(o.clubs))
             AND (o.starts_on IS NULL OR o.starts_on <= platform.local(now(), c.zone_moments, c.zone_offsets)::date)
             AND (o.ends_on IS NULL OR o.ends_on >= platform.local(now(), c.zone_moments, c.zone_offsets)::date)) AS sells,
           (SELECT min(provider) FROM billing.provider_account WHERE club_id = c.id AND state = 'on') AS provider,
           EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = c.id AND state = 'on' AND provider <> $1) AS real,
           EXISTS (SELECT 1 FROM billing.provider_refusal r JOIN billing.provider_account a ON a.id = r.provider_account_id WHERE a.club_id = c.id AND a.state = 'on' AND r.ended_at IS NULL) AS refused,
           EXISTS (SELECT 1 FROM platform.run_by WHERE club_id = c.id AND area = 'payments' AND runner = 'there') AS elsewhere,
           b.bills, b.day AS bill_day, coalesce(b.bills AND b.paused_at IS NOT NULL AND b.paused_why IS NOT NULL, false) AS stopped,
           EXISTS (SELECT 1 FROM access.point WHERE club_id = c.id AND closed_at IS NULL) AS points,
           EXISTS (SELECT 1 FROM desk.club_pay_method WHERE club_id = c.id) AS pay_ways,
           EXISTS (SELECT 1 FROM documents.requirement WHERE (club_id IS NULL OR club_id = c.id) AND ended_at IS NULL) AS papers,
           EXISTS (SELECT 1 FROM messages.club_rule WHERE club_id = c.id AND sends_from IS NOT NULL) AS sends
         FROM platform.club c LEFT JOIN billing.by_itself b ON b.club_id = c.id WHERE c.state <> 'closed' ORDER BY c.name, c.id"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(PRETEND).fetch_all(db).await?)
}

/// Tidewater North, or Tidewater North and 2 more.
fn some(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).into(),
        [one, more @ ..] => format!("{one} and {} more", more.len()),
    }
}

fn without(clubs: &[ClubNow], has: impl Fn(&ClubNow) -> bool) -> Vec<&str> {
    clubs.iter().filter(|c| !has(c)).map(|c| c.name.as_str()).collect()
}

fn club(clubs: &[ClubNow]) -> Seen {
    if clubs.is_empty() {
        return seen(
            "todo",
            "There is no club yet.",
            "Add the first one with its country, currency and time zone. If you move from another system, bring your data first: your clubs are in it.",
        );
    }
    match &without(clubs, |c| c.hours)[..] {
        [] => seen(
            "done",
            if clubs.len() == 1 { format!("{} has its opening hours.", clubs[0].name) } else { format!("{} clubs have their opening hours.", clubs.len()) },
            "",
        ),
        none => seen("todo", format!("No opening hours yet: {}.", some(none)), "Write them once, for every day of the week.").part("hours"),
    }
}

async fn plans(db: &mut PgConnection, clubs: &[ClubNow]) -> Result<Seen> {
    let sql = format!(
        "{NOW} SELECT (SELECT count(*) FROM now WHERE kind = 'plan'), (SELECT count(*) FROM catalog.draft d JOIN catalog.item i ON i.id = d.item_id WHERE i.kind IN ('plan', 'price') AND NOT d.retires)"
    );
    let (live, drafts): (i64, i64) = sqlx::query_as(crate::db::fixed(sql)).fetch_one(db).await?;
    let missing = without(clubs, |c| c.sells);
    Ok(if live > 0 && !clubs.is_empty() && missing.is_empty() {
        seen("done", if live == 1 { "One plan can be sold.".into() } else { format!("{live} plans can be sold.") }, "")
    } else if drafts > 0 {
        seen(
            "waiting",
            "A plan or a price is written and not published yet.",
            "Somebody else approves it, never the one who wrote it. A plan is published together with its price: put them in one release.",
        )
        .part("changes")
    } else if live == 0 {
        seen("todo", "There is no plan yet.", "Write a plan and its price. Somebody else has to approve them, so a second administrator comes first.")
    } else {
        seen(
            "wrong",
            format!("No plan has a price at {}.", if clubs.is_empty() { "any club".into() } else { some(&missing) }),
            "Give a plan a price in the currency of the club.",
        )
        .part("prices")
    })
}

async fn data(db: &mut PgConnection) -> Result<Seen> {
    let (done, moving): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.import_batch WHERE state = 'done'), EXISTS (SELECT 1 FROM platform.move WHERE state = 'preparing')",
    )
    .fetch_one(&mut *db)
    .await?;
    let last: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT name, state, failure FROM platform.import_batch ORDER BY created_at DESC, id DESC LIMIT 1").fetch_optional(db).await?;
    Ok(match last {
        Some((name, state, failure)) if state == "failed" => seen(
            "wrong",
            format!("{name} did not come in. {}", failure.unwrap_or_default()).trim().to_string(),
            "Open it to see what to correct, and bring it again. Nothing is saved twice.",
        ),
        _ if moving => seen("waiting", "A club is on its way from another system.", "Go on where you left it."),
        _ if done => seen("done", "Your data is here.", ""),
        Some((name, ..)) => seen("waiting", format!("{name} is not saved yet."), "Open it, look at what was found and load it."),
        None => seen(
            "todo",
            "Nothing was brought from another system.",
            "Bring clubs, people and memberships as files. Nothing is saved until you have looked at it. A new club without members leaves this for later.",
        ),
    })
}

async fn payments(app: &App, db: &mut PgConnection, clubs: &[ClubNow]) -> Result<Seen> {
    if let Some(why) = refused(app, PRETEND) {
        return Ok(seen("not_yet", why, ""));
    }
    let last: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT a.answer FROM billing.provider_account p CROSS JOIN LATERAL
           (SELECT answer, answered_at FROM billing.provider_ask WHERE provider_account_id = p.id AND answered_at IS NOT NULL ORDER BY answered_at DESC LIMIT 1) a
         WHERE p.state = 'on' ORDER BY a.answered_at DESC LIMIT 1",
    )
    .fetch_optional(db)
    .await?;
    let keys =
        "Choose the provider for each club, and the name its keys are kept under. The keys go into AWS Secrets Manager by hand, never through this page.";
    let missing = without(clubs, |c| c.provider.is_some());
    let refuses = without(clubs, |c| !c.refused);
    Ok(if clubs.is_empty() {
        seen("todo", "Add a club first. Every club has its own account with a provider.", keys).part("club")
    } else if missing.len() == clubs.len() {
        seen("todo", "No payment provider is connected. Cash, checks and wires can be written down.", keys)
    } else if !refuses.is_empty() {
        seen(
            "wrong",
            format!("The provider refuses to work for {}. Nothing is charged there.", some(&refuses)),
            "Put the key right, and look whether your account with the provider is open. Then press The provider accepts it again.",
        )
    } else if last.and_then(|l| l.0).as_deref() == Some("refused") {
        seen(
            "wrong",
            "The provider did not take the last question Harbor asked.",
            "Look whether the keys are stored under the name you chose, and whether they are still good.",
        )
    } else if !missing.is_empty() {
        seen("todo", format!("Not connected yet: {}.", some(&missing)), keys)
    } else if clubs.iter().any(|c| c.real) {
        seen("done", "A payment provider is connected. The next step shows whether it works.", "")
    } else if app.work == Work::Queue {
        seen("todo", "Only the demo provider is connected, and it takes no real money.", keys)
    } else {
        seen("done", "The demo provider is connected. It takes no real money.", "")
    })
}

async fn test_payment(app: &App, db: &mut PgConnection) -> Result<Seen> {
    if let Some(why) = refused(app, PRETEND) {
        return Ok(seen("not_yet", why, ""));
    }
    // Payments of the old system came in with their old dates, and prove nothing about this provider.
    let taken = "p.club_id = a.club_id AND p.created_at >= a.created_at AND p.provider_account_id = a.id AND p.cause <> 'history'";
    let paid: Option<String> = sqlx::query_scalar(crate::db::fixed(format!(
        "SELECT a.provider FROM billing.provider_account a WHERE a.state = 'on' AND EXISTS (SELECT 1 FROM billing.payment p WHERE {taken} AND p.state = 'paid')
         ORDER BY a.provider = '{PRETEND}' LIMIT 1"
    )))
    .fetch_optional(&mut *db)
    .await?;
    if let Some(provider) = paid {
        let with = if provider == PRETEND { " It was not real money." } else { "" };
        return Ok(seen("done", format!("A payment went through.{with}"), ""));
    }
    let last: Option<(String, Option<String>)> = sqlx::query_as(crate::db::fixed(format!(
        "SELECT l.state, l.why FROM billing.provider_account a CROSS JOIN LATERAL
           (SELECT p.state, coalesce(p.decline_text, p.look) AS why, p.created_at FROM billing.payment p WHERE {taken} ORDER BY p.created_at DESC LIMIT 1) l
         WHERE a.state = 'on' ORDER BY l.created_at DESC LIMIT 1"
    )))
    .fetch_optional(db)
    .await?;
    let how = "Sell a membership to somebody made up, store a card and charge it. Then give the money back. Use a test account of the provider.";
    Ok(match last {
        None => seen("todo", "No payment was taken through a provider yet.", how),
        Some((state, why)) if state == "declined" || state == "missed" => seen(
            "wrong",
            format!("The last payment did not go through. {}", why.unwrap_or_default()).trim().to_string(),
            "Open Payments and look at it, then try again.",
        )
        .part("payments"),
        Some(_) => seen("waiting", "A payment is on its way.", "Open Payments to follow it.")
            .part("payments")
            .takes("A card takes seconds, and a bank payment takes days."),
    })
}

/// Who bills each club, and on which day. Where another system still charges the members, there is nothing to decide yet.
fn billing(clubs: &[ClubNow]) -> Seen {
    let stopped = without(clubs, |c| c.elsewhere || !c.stopped);
    let open = without(clubs, |c| c.elsewhere || c.bills.is_some());
    let own: Vec<&ClubNow> = clubs.iter().filter(|c| !c.elsewhere && c.bills == Some(true)).collect();
    let by_hand = clubs.iter().filter(|c| !c.elsewhere && c.bills == Some(false)).count();
    if clubs.is_empty() {
        seen("todo", "Add a club first. Every club has its own billing day.", "Then choose the day of the month, and who starts the billing.").part("club")
    } else if !stopped.is_empty() {
        seen(
            "wrong",
            format!("Harbor paused billing for {}. Nobody is billed there.", some(&stopped)),
            "Open Billing runs, read why, and press Go on once it is right.",
        )
        .part("runs")
    } else if !open.is_empty() {
        let decide = seen(
            "todo",
            format!("Nobody has decided who bills {}.", some(&open)),
            "Choose the day of the month, and whether Harbor bills by itself on that day or a person starts each month.",
        );
        if clubs.len() > 1 { decide.part("clubs") } else { decide }
    } else {
        let by_itself = match own[..] {
            [] => String::new(),
            [one] => format!("Harbor bills {} by itself on day {} of each month.", one.name, one.bill_day.unwrap_or(1)),
            [first, ..] if own.iter().all(|c| c.bill_day == first.bill_day) => {
                format!("Harbor bills {} clubs by itself on day {} of each month.", own.len(), first.bill_day.unwrap_or(1))
            }
            _ => format!("Harbor bills {} clubs by itself, each on its own day.", own.len()),
        };
        let person = match by_hand {
            0 => String::new(),
            1 if clubs.len() == 1 => "A person starts the billing of each month.".into(),
            1 => "A person starts the billing of one club.".into(),
            n => format!("A person starts the billing of {n} clubs."),
        };
        let there = if own.is_empty() && by_hand == 0 { "Another system charges the members. Harbor bills nobody." } else { "" };
        seen("done", [by_itself.as_str(), person.as_str(), there].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "), "")
    }
}

async fn password(db: &mut PgConnection, me: Uuid) -> Result<Seen> {
    let (set, directory): (bool, Option<String>) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.staff_identity WHERE staff_user_id = $1 AND provider_id IS NULL),
           (SELECT p.name FROM platform.staff_identity i JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE i.staff_user_id = $1 AND p.on_at IS NOT NULL LIMIT 1)",
    )
    .bind(me)
    .fetch_one(db)
    .await?;
    Ok(if set {
        seen("done", "You have signed in with your password.", "")
    } else if let Some(name) = directory {
        seen("done", format!("You sign in with {name}."), "")
    } else {
        seen("todo", "You came in with a link from an email.", "An email with a first password is on its way to you. Sign in with it once and choose your own.")
            .otherwise("Look in the spam folder.")
    })
}

async fn doors(db: &mut PgConnection, clubs: &[ClubNow]) -> Result<Seen> {
    let how = "Add every desk and door people come in by. A desk needs nothing more than a scanner that types. A door that opens by itself needs a machine.";
    if clubs.is_empty() {
        return Ok(seen("todo", "Add a club first. Every club has its own desks and doors.", how).part("club"));
    }
    let missing = without(clubs, |c| c.points);
    if !missing.is_empty() {
        return Ok(seen("todo", format!("No desk or door yet: {}.", some(&missing)), how));
    }
    // A desk may be switched off at night. A door may not.
    let quiet: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM access.machine WHERE kind <> 'desk' AND switched_off_at IS NULL AND paired_at IS NOT NULL AND last_seen_at < now() - interval '1 day' ORDER BY last_seen_at, id",
    )
    .fetch_all(db)
    .await?;
    let quiet: Vec<&str> = quiet.iter().map(String::as_str).collect();
    Ok(if quiet.is_empty() {
        seen(
            "done",
            if clubs.len() == 1 { format!("{} has a place to check in.", clubs[0].name) } else { format!("{} clubs have a place to check in.", clubs.len()) },
            "",
        )
    } else {
        seen(
            "wrong",
            format!("Harbor has not heard from {} for more than a day.", some(&quiet)),
            "Look whether the machine is on and has a connection. Switch it off in Harbor if it is gone.",
        )
        .part("machines")
    })
}

fn pay_ways(clubs: &[ClubNow]) -> Seen {
    let how = "Switch on what each club takes at its desks, such as cash, a check or on account.";
    if clubs.is_empty() {
        return seen("todo", "Add a club first. Every club has its own ways to pay.", how).part("club");
    }
    match &without(clubs, |c| c.pay_ways)[..] {
        [] => seen(
            "done",
            if clubs.len() == 1 { format!("{} can sell at the desk.", clubs[0].name) } else { format!("{} clubs can sell at the desk.", clubs.len()) },
            "",
        ),
        none => seen("todo", format!("Nothing can be paid at the desk yet: {}.", some(none)), how),
    }
}

async fn papers(db: &mut PgConnection, clubs: &[ClubNow]) -> Result<Seen> {
    let (texts, published): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE EXISTS (SELECT 1 FROM documents.template_version v WHERE v.template_id = t.id AND v.published_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM documents.text_called_off o WHERE o.version_id = v.id)))
         FROM documents.template t JOIN documents.template_kind k ON k.code = t.kind AND k.signed WHERE t.retired_at IS NULL",
    )
    .fetch_one(db)
    .await?;
    let missing = without(clubs, |c| c.papers);
    let how = "Choose the text, and who has to sign it.";
    Ok(if !clubs.is_empty() && missing.is_empty() {
        seen("done", "Harbor asks members for their signature.", "")
    } else if texts == 0 {
        seen(
            "todo",
            "There is nothing to sign yet.",
            "Write your waiver or contract and publish it, and then choose who signs it. Ask your lawyer to read it first.",
        )
    } else if published == 0 {
        seen("todo", "A text is written and not published yet.", "Open it and publish it. Then choose who signs it.").part("texts")
    } else if missing.len() == clubs.len() {
        seen("todo", "Nobody has to sign anything yet.", how).part("rules")
    } else {
        seen("todo", format!("Nobody has to sign anything yet: {}.", some(&missing)), how).part("rules")
    })
}

async fn messages(app: &App, db: &mut PgConnection, clubs: &[ClubNow]) -> Result<Seen> {
    // Files on this machine reach nobody, which is right only where Harbor is tried out.
    let sends: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM messages.adapter WHERE switched_on AND channel = 'email' AND (kind <> 'outbox' OR $1))")
        .bind(app.work != Work::Queue)
        .fetch_one(&mut *db)
        .await?;
    let missing = without(clubs, |c| c.sends);
    let how = "Write the address of the club and its quiet hours, and press Start. If another system still writes to these members, switch it off first.";
    Ok(if clubs.is_empty() {
        seen("todo", "Add a club first. Every club begins to send on its own day.", how).part("club")
    } else if !sends && missing.len() < clubs.len() {
        seen("wrong", "Messages have no way out, so no email reaches a member.", "Switch on a way to send email, or add one.")
    } else if !sends && domains::can(app) {
        before_sending(domains::all(app).await?)
    } else if let Some(held) = held_up(app, db).await? {
        held
    } else if !sends {
        let add = if app.team.is_some() {
            "Add one with the email your members can answer to. Harbor sends from its own address under your name. Then start sending at each club."
        } else {
            "Add one with an address you have verified in Amazon SES. Then start sending at each club."
        };
        seen("todo", "There is no way to send email yet.", add)
    } else if !missing.is_empty() {
        seen("todo", format!("No messages to members yet: {}.", some(&missing)), how)
    } else {
        seen(
            "done",
            if clubs.len() == 1 { format!("{} writes to its members.", clubs[0].name) } else { format!("{} clubs write to their members.", clubs.len()) },
            "",
        )
    })
}

/// How far the domain of the club is, while nothing can be sent yet.
fn before_sending(all: Vec<SendingDomain>) -> Seen {
    let at = |state: &str| all.iter().find(|d| d.state == state);
    if let Some(d) = at("verified") {
        let add = format!("Under Set up messages, add a way to send with an address at {}. Then start sending at each club.", d.domain);
        return seen("todo", format!("{} can send email.", d.domain), add);
    }
    if let Some(d) = at("waiting").or_else(|| at("asking")) {
        let found = format!("Amazon SES has not found the records of {} yet.", d.domain);
        return seen("waiting", found, "Add the records under Set up messages where your domain is managed. Harbor looks again by itself.")
            .takes("Minutes up to three days");
    }
    if let Some(d) = all.into_iter().next() {
        return seen("wrong", format!("{} cannot send email.", d.domain), d.problem.unwrap_or_else(|| "Look at it under Set up messages.".into()));
    }
    seen(
        "todo",
        "There is no way to send email yet.",
        "Enter the domain of the club under Set up messages. Harbor sets it up in Amazon SES and shows the records it needs.",
    )
}

/// AWS does not let this account write to everybody, and nothing else sends the email of the club.
async fn held_up(app: &App, db: &mut PgConnection) -> Result<Option<Seen>> {
    let only_ses: bool =
        sqlx::query_scalar("SELECT coalesce(bool_and(kind = 'ses'), false) FROM messages.adapter WHERE switched_on AND channel = 'email' AND kind <> 'outbox'")
            .fetch_one(db)
            .await?;
    if !only_ses || !domains::can(app) {
        return Ok(None);
    }
    let Some(account) = domains::all(app).await?.into_iter().find_map(|d| d.account) else { return Ok(None) };
    Ok(if !account.sending {
        Some(seen(
            "wrong",
            "AWS has stopped email from this account.",
            "An administrator of the AWS account can see why in Amazon SES, under Reputation metrics.",
        ))
    } else if account.everyone {
        None
    } else if account.review.as_deref() == Some("PENDING") {
        let mend = "AWS answers the administrator of the account by email. Until then email reaches only addresses that are verified in Amazon SES.";
        Some(seen("waiting", "AWS is looking at the request to write to anybody.", mend))
    } else {
        let mend = "An administrator of the AWS account asks AWS for production access. The link is under Set up messages.";
        Some(seen("wrong", "Email reaches only addresses that are verified in Amazon SES.", mend))
    })
}

/// Who can do a step, and the permission it asks for. Nothing where it is done outside Harbor.
fn who(step: &str) -> (&'static str, Option<&'static str>) {
    match step {
        "password" => ("You", None),
        "address" => ("Whoever manages your domain, and an administrator of the AWS account", None),
        "administrator" => ("An administrator", Some("staff.manage")),
        "sign_in" => ("An administrator, with whoever runs Microsoft, Okta or Google for your staff", Some("settings.manage")),
        "alarms" => ("Whoever reads the email the alarms go to", None),
        "backups" => ("An administrator of the AWS account", None),
        "club" => ("An administrator", Some("settings.manage")),
        "plans" => ("Somebody who writes plans, and somebody else who approves them", Some("content.write")),
        "data" => ("An administrator, with the files of your old system", Some("imports.run")),
        "payments" => ("An administrator. The keys need an administrator of the AWS account", Some("settings.manage")),
        "billing" => ("An administrator who also bills members", Some("billing.write")),
        "doors" | "pay_ways" => ("Somebody who manages doors, entry and what is sold", Some("access.manage")),
        "papers" => ("Somebody who writes what is signed", Some("documents.write")),
        "messages" => ("An administrator", Some("settings.manage")),
        _ => ("Somebody who takes payments", Some("billing.write")),
    }
}

/// Which steps this Harbor has. Whoever runs a server with many teams looks after its address, alarms and backups.
fn here(app: &App, step: &str) -> bool {
    match step {
        _ if app.place.is_some() => false,
        "password" => app.team.is_some() && app.sign_in.password.is_some(),
        "address" | "alarms" | "backups" => app.team.is_none() && app.work == Work::Queue,
        _ => true,
    }
}

fn staff_only(caller: &Caller) -> Result<Uuid> {
    caller.need("settings.manage")?;
    caller.person()
}

/// How many steps are left that nobody put off, and whether every one is settled.
#[derive(Serialize, ToSchema, sqlx::FromRow)]
pub struct SetupLeft {
    pub left: i32,
    pub finished: bool,
}

/// As it was found last. Nobody waits for the steps to be looked at because of this.
pub async fn left(db: &mut PgConnection) -> Result<Option<SetupLeft>> {
    Ok(sqlx::query_as("SELECT left_now AS left, finished FROM platform.setup_now WHERE left_now IS NOT NULL").fetch_optional(db).await?)
}

/// Looks at every step by itself, so that one that breaks later is seen.
pub async fn keep(app: &App) -> Result<()> {
    if app.place.is_some() {
        return Ok(());
    }
    let found = look(app, None).await?;
    // An install that does not update itself has nobody else who looks at it every hour.
    if found.can_look && found.checked_at.is_none_or(|at| at < Utc::now() - TimeDelta::minutes(50)) {
        ask_aws(app).await?;
    }
    Ok(())
}

/// Once a minute for the whole install, whoever asks and however often.
async fn ask_aws(app: &App) -> Result<()> {
    let due = sqlx::query("UPDATE platform.setup_now SET asked_at = now() WHERE asked_at IS NULL OR asked_at < now() - interval '55 seconds'")
        .execute(&app.pool)
        .await?
        .rows_affected();
    if due > 0 {
        app.files.put(LOOK, serde_json::to_vec(&json!({ "look": true }))?).await?;
    }
    Ok(())
}

async fn look(app: &App, by: Option<(&Caller, Uuid)>) -> Result<Setup> {
    let on_aws = here(app, "address");
    let mut install: Install = match on_aws {
        true => app.files.get(FOUND).await?.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
        false => Install::default(),
    };
    let (now, checked_at) = (Utc::now(), install.checked_at);
    if checked_at.is_none_or(|at| at < now - STALE) {
        install = Install::default();
    }
    let known = install.checked_at.is_some();
    let mut db = app.pool.acquire().await?;
    let db = &mut *db;
    let left: Vec<(String, Option<String>, DateTime<Utc>)> =
        sqlx::query_as("SELECT step, by ->> 'name', at FROM platform.setup_later WHERE later").fetch_all(&mut *db).await?;
    let mut left: HashMap<String, SetupLater> = left.into_iter().map(|(step, by, at)| (step, SetupLater { by, at })).collect();
    let open = clubs(db).await?;
    let mut steps = vec![];
    for code in STEPS.into_iter().filter(|s| here(app, s) && (by.is_some() || *s != "password")) {
        let s = match code {
            "password" => match by {
                Some((_, me)) => password(db, me).await?,
                None => continue,
            },
            "address" if !known => not_known("the address"),
            "address" => address(&install.address, now),
            "administrator" => administrators(db).await?,
            "sign_in" => sign_in(db).await?,
            "alarms" if !known => not_known("the alarms"),
            "alarms" => alarms(&install.alarms),
            "backups" if !known => not_known("the backups"),
            "backups" => backups(&install.backups, now),
            "club" => club(&open),
            "plans" => plans(db, &open).await?,
            "data" => data(db).await?,
            "payments" => payments(app, db, &open).await?,
            "billing" => billing(&open),
            "doors" => doors(db, &open).await?,
            "pay_ways" => pay_ways(&open),
            "papers" => papers(db, &open).await?,
            "messages" => messages(app, db, &open).await?,
            _ => test_payment(app, db).await?,
        };
        let (who, needs) = who(code);
        let settled = matches!(s.state, "done" | "not_yet");
        let later = left.remove(code).filter(|_| !settled);
        steps.push(SetupStep {
            code: code.into(),
            state: s.state.into(),
            part: s.part.map(Into::into),
            found: s.found,
            mend: s.mend,
            takes: s.takes.map(Into::into),
            otherwise: s.otherwise.map(Into::into),
            late: s.late && !settled,
            copy: s.copy,
            who: who.into(),
            may: needs.is_none_or(|p| by.is_some_and(|(caller, _)| caller.need(p).is_ok())),
            on_today: !settled && (later.is_none() || STAY.contains(&code)),
            later,
        });
    }
    let next = steps.iter().find(|s| !matches!(s.state.as_str(), "done" | "not_yet") && s.later.is_none()).map(|s| s.code.clone());
    // The password is a step of one person, and the others are the same for everybody.
    let shared = || steps.iter().filter(|s| s.code != "password");
    let left = shared().filter(|s| s.on_today).count() as i32;
    let finished = shared().all(|s| matches!(s.state.as_str(), "done" | "not_yet"));
    sqlx::query("UPDATE platform.setup_now SET left_now = $1, finished = $2 WHERE (left_now, finished) IS DISTINCT FROM ($1, $2)")
        .bind(left)
        .bind(finished)
        .execute(&mut *db)
        .await?;
    Ok(Setup { steps, next, checked_at, can_look: on_aws })
}

/// Every step of setting Harbor up, and how each one stands now. Only a person can do this.
#[utoipa::path(get, path = "/v1/setup", operation_id = "readSetupSteps", tag = "Setup", responses((status = 200, body = Setup)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<Setup>> {
    let me = staff_only(&caller)?;
    // The step about administrators says what became of their invitations.
    crate::staff::settle(&app, None).await?;
    if domains::can(&app) {
        domains::settle(&app).await?;
    }
    Ok(Json(look(&app, Some((&caller, me))).await?))
}

/// Look at the address, the alarms and the backups again. AWS is asked once a minute at most, whoever asks. The answer comes under a later `checked_at`. Only a person can do this.
#[utoipa::path(post, path = "/v1/setup/look", operation_id = "checkSetupSteps", tag = "Setup", responses((status = 202), (status = 409, body = Problem)))]
pub async fn ask(State(app): State<App>, caller: Caller) -> Result<StatusCode> {
    staff_only(&caller)?;
    if !here(&app, "address") {
        return Err(Error::conflict("This copy of Harbor is not installed on AWS, so there is nothing to look at from outside."));
    }
    ask_aws(&app).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LeaveStep {
    /// True to leave it for later, false to take it up again.
    pub later: bool,
}

/// Leave a step for later, or take it up again. Only a person can do this.
#[utoipa::path(put, path = "/v1/setup/steps/{step}", operation_id = "leaveSetupStep", tag = "Setup", params(("step" = String, Path)), request_body = LeaveStep,
    responses((status = 200, body = Setup), (status = 404, body = Problem)))]
pub async fn leave(State(app): State<App>, caller: Caller, Path(step): Path<String>, body: Sent<LeaveStep>) -> Result<Json<Setup>> {
    let me = staff_only(&caller)?;
    let Json(body) = body?;
    if !STEPS.contains(&step.as_str()) || !here(&app, &step) {
        return Err(Error::not_found("step"));
    }
    let actor = caller.actor();
    let mut tx = app.pool.begin().await?;
    let changed = sqlx::query(
        "INSERT INTO platform.setup_later AS s (step, later, by) VALUES ($1, $2, $3)
         ON CONFLICT (step) DO UPDATE SET later = excluded.later, by = excluded.by, at = now() WHERE s.later <> excluded.later",
    )
    .bind(&step)
    .bind(body.later)
    .bind(&actor)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed > 0 {
        let action = if body.later { "setup.left" } else { "setup.taken_up" };
        audit(&mut tx, &actor, action, ("setup", Uuid::now_v7()), None, None, Some(json!({ "step": step }))).await?;
    }
    tx.commit().await?;
    Ok(Json(look(&app, Some((&caller, me))).await?))
}
