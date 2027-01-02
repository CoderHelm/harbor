//! Notices and answers of a provider that nobody could take in yet.
//!
//! On AWS a queue announces each file a few times and then gives it up. The file is the work and stays in the bucket, so
//! Harbor stores it once more, which announces it anew: soon at first and every six hours after a day. Questions about
//! money are left out. The regular work asks a new one about every payment without an answer, by its own rules.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, TimeDelta, Utc};
use futures_util::StreamExt;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::payments::{Heard, same_place};
use super::provider::{self, Ask};
use crate::app::{App, Job, Work};
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

/// The queues try for up to half an hour, and for most of an hour. Until then a file is no reason for anything.
const QUEUE_ASKS: TimeDelta = TimeDelta::minutes(45);
const QUEUE_WRITES: TimeDelta = TimeDelta::minutes(75);
/// After that nothing changes any more, such as when the provider deleted what a notice is about.
const TRIED_FOR: TimeDelta = TimeDelta::days(30);
/// How long one press goes on. What it had no time for goes back by itself.
const PRESS_LASTS: TimeDelta = TimeDelta::minutes(30);
/// How long one round stores files again, and how many at once. Billing runs wait for the same regular work.
const AT_MOST: Duration = Duration::from_secs(60);
const AT_ONCE: usize = 16;
/// How long ago the keys of an account were compared before it is done again. The regular work comes every five minutes.
const COMPARED: TimeDelta = TimeDelta::minutes(50);

/// When a file is stored again that was made then and stored last then.
fn next(made: DateTime<Utc>, stored: DateTime<Utc>, first: TimeDelta) -> DateTime<Utc> {
    let tried_for = stored - made;
    stored
        + if tried_for < TimeDelta::minutes(5) {
            first
        } else if tried_for < TimeDelta::hours(2) {
            TimeDelta::hours(1)
        } else if tried_for < TimeDelta::hours(5) {
            TimeDelta::hours(3)
        } else {
            TimeDelta::hours(6)
        }
}

/// When a file was made. Its name ends in an id that says so.
pub(super) fn made(key: &str) -> Option<DateTime<Utc>> {
    let name = key.rsplit('/').next()?.strip_suffix(".json")?;
    let id = Uuid::parse_str(name.get(name.len().checked_sub(36)?..)?).ok()?;
    let (secs, nanos) = id.get_timestamp()?.to_unix();
    DateTime::from_timestamp(i64::try_from(secs).ok()?, nanos)
}

/// Whose a file is, why it waits and what it points to, all from its name. None for one that is not for here.
fn of(key: &str) -> Option<(Uuid, &'static str, Option<String>)> {
    let read = |rest: &str| Some((Uuid::try_parse(rest.get(..36)?).ok()?, Uuid::try_parse(rest.get(37..73)?).ok()?));
    if let Some(rest) = key.strip_prefix(provider::NOTICE) {
        return Some((read(rest)?.0, "unread", None));
    }
    let (account, answer) = read(key.strip_prefix(provider::HEARD)?)?;
    Some((account, "unwritten", Some(provider::answer_file(answer))))
}

#[derive(Clone)]
struct Piece {
    /// The file that is announced.
    key: String,
    /// What it points to, which has to stay as long.
    with: Option<String>,
    account: Uuid,
    cause: &'static str,
    made: DateTime<Utc>,
    stored: DateTime<Utc>,
    next: DateTime<Utc>,
}

/// What the queues gave up, the oldest first. No file is read for this, so many of them take no longer.
async fn pieces(app: &App) -> Result<Vec<Piece>> {
    let now = Utc::now();
    let mut out = Vec::new();
    for (folder, first) in [("payments/asks", QUEUE_ASKS), ("jobs", QUEUE_WRITES)] {
        for (key, stored) in app.files.list_with_times(folder).await? {
            let Some((account, cause, with)) = of(&key) else { continue };
            let Some(made) = made(&key).filter(|made| now - *made > first) else { continue };
            out.push(Piece { next: next(made, stored, first), key, with, account, cause, made, stored });
        }
    }
    out.sort_by_key(|p| p.made);
    Ok(out)
}

enum Does {
    SendBack,
    Drop,
}

/// Does this with each file, some at once, until time runs out. Gives back which it was done with.
async fn each(app: &App, pieces: Vec<Piece>, until: Instant, does: Does) -> HashSet<String> {
    let does = &does;
    futures_util::stream::iter(pieces)
        .take_while(|_| std::future::ready(Instant::now() < until))
        .map(|piece| async move {
            let done = match does {
                Does::SendBack => send_back(app, &piece).await,
                Does::Drop => drop_it(app, &piece).await,
            };
            if let Err(e) = &done {
                tracing::error!(key = piece.key, error = %e, "payment work that waits could not be moved");
            }
            done.is_ok().then_some(piece.key)
        })
        .buffer_unordered(AT_ONCE)
        .filter_map(std::future::ready)
        .collect()
        .await
}

fn until(deadline: Option<Instant>) -> Instant {
    let most = Instant::now() + AT_MOST;
    deadline.map_or(most, |d| d.min(most))
}

async fn send_back(app: &App, piece: &Piece) -> anyhow::Result<()> {
    if let Some(with) = &piece.with {
        app.files.store_again(with).await?;
        mark_again(app, with).await?;
    }
    app.files.store_again(&piece.key).await?;
    Ok(())
}

/// As long as an answer waits, nobody may decide about its payment without it.
async fn mark_again(app: &App, file: &str) -> anyhow::Result<()> {
    let (Some(bytes), Some(answer)) = (app.files.get(file).await?, provider::answer_of(file)) else { return Ok(()) };
    // One that cannot be read goes back all the same.
    let Ok(h) = serde_json::from_slice::<Heard>(&bytes) else { return Ok(()) };
    provider::mark_again(&app.files, &h.ask.what, &h.said, answer).await
}

/// Nobody could read it for a month, so nobody ever will. What it was about goes on the list of news that fits nobody, where a person sees it.
async fn drop_it(app: &App, piece: &Piece) -> anyhow::Result<()> {
    let ask: Option<Ask> = match (&piece.with, app.files.get(piece.with.as_ref().unwrap_or(&piece.key)).await?) {
        (_, None) => None,
        (None, Some(bytes)) => serde_json::from_slice(&bytes).ok(),
        (Some(_), Some(bytes)) => serde_json::from_slice::<Heard>(&bytes).ok().map(|h| h.ask),
    };
    let about = ask.map_or_else(|| vec![("notice".to_owned(), None)], |a| a.in_short());
    let file = piece.key.rsplit('/').next().unwrap_or_default();
    for (n, (kind, reference)) in about.into_iter().enumerate() {
        // Not under the provider's own id, or the same notice would count as read if it came again.
        sqlx::query(
            "INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, found, seen, received_at)
             SELECT id, $2, $3, 'dropped', true, jsonb_build_object('payment_ref', $4::text), $5 FROM billing.provider_account WHERE id = $1 ON CONFLICT DO NOTHING",
        )
        .bind(piece.account)
        .bind(format!("dropped:{file}:{n}"))
        .bind(kind)
        .bind(reference)
        .bind(piece.made)
        .execute(&app.pool)
        .await?;
    }
    app.files.remove(&piece.key).await?;
    if let Some(with) = &piece.with {
        app.files.remove(with).await?;
    }
    tracing::error!(account = %piece.account, file = piece.key, made = %piece.made, "payment work that could not be done for 30 days was dropped");
    Ok(())
}

/// Sends back what is due, and writes down what waits, for the billing page. What it has no time for is counted, and goes back in the next round.
pub(crate) async fn look(app: &App, deadline: Option<Instant>) -> Result<()> {
    if app.work != Work::Queue || app.place.is_some() || app.team.is_some() {
        return Ok(());
    }
    let (now, until) = (Utc::now(), until(deadline));
    let (old, mut all): (Vec<Piece>, Vec<Piece>) = pieces(app).await?.into_iter().partition(|p| now - p.made > TRIED_FOR);
    each(app, old, until, Does::Drop).await;
    let due = all.iter().filter(|p| p.next <= now).cloned().collect();
    let sent = each(app, due, until, Does::SendBack).await;
    for piece in all.iter_mut().filter(|p| sent.contains(&p.key)) {
        piece.next = next(piece.made, now, QUEUE_ASKS);
    }
    let mut lines: BTreeMap<(Uuid, &'static str), (i64, DateTime<Utc>, Option<DateTime<Utc>>)> = BTreeMap::new();
    let mut add = |account, cause, made: DateTime<Utc>, next: Option<DateTime<Utc>>| {
        let line = lines.entry((account, cause)).or_insert((0, made, next));
        *line = (line.0 + 1, line.1.min(made), line.2.min(next));
    };
    for p in &all {
        add(p.account, p.cause, p.made, Some(p.next));
    }
    // `notices/unread/<account>/<name of the keys>/<file>`
    let kept = app.files.list_up_to(provider::UNREAD, 10 * provider::KEEPS).await?;
    let mut unread: BTreeMap<Uuid, Vec<(DateTime<Utc>, Option<&str>)>> = BTreeMap::new();
    for key in &kept {
        let token =
            [(provider::BY_TOKEN_KEY, "token_signature"), (provider::NO_TOKEN_KEY, "token_key")].into_iter().find(|(part, _)| key.contains(part)).map(|t| t.1);
        if let (Some(Ok(account)), Some(made)) = (key.rsplit('/').nth(2).map(str::parse), made(key)) {
            unread.entry(account).or_default().push((made, token));
        }
    }
    // What this could not do is said at the end.
    let asked = compare_keys(app, unread.keys().copied().chain(all.iter().filter(|p| p.cause == "unread").map(|p| p.account)).collect(), until).await;
    let mut tx = app.pool.begin().await?;
    let accounts: HashMap<Uuid, Option<DateTime<Utc>>> = sqlx::query_as::<_, (Uuid, Option<DateTime<Utc>>)>(
        "SELECT p.id, (SELECT max(n.received_at) FROM billing.provider_notice n WHERE n.provider_account_id = p.id AND NOT n.found AND NOT (p.provider = 'adyen' AND n.kind LIKE '%.%')) FROM billing.provider_account p",
    )
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    for (account, all) in &unread {
        let Some(last) = accounts.get(account) else { continue };
        let full = all.len() >= provider::KEEPS;
        // Those about stored cards have a key of their own, and only their own news says whether it fits.
        let last_token: Option<DateTime<Utc>> = if all.iter().any(|(_, token)| token.is_some()) {
            sqlx::query_scalar("SELECT max(received_at) FROM billing.provider_notice WHERE provider_account_id = $1 AND NOT found AND kind LIKE '%.%'")
                .bind(account)
                .fetch_one(&mut *tx)
                .await?
        } else {
            None
        };
        // Anyone can send a fake notice. Only when none fits any more is it likely to be the key.
        for (made, token) in all {
            let (last, cause) = token.map_or((last, "signature"), |cause| (&last_token, cause));
            if full || last.is_none_or(|last| *made > last) {
                add(*account, if full { "full" } else { cause }, *made, None);
            }
        }
    }
    let was: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.waiting_work)").fetch_one(&mut *tx).await?;
    if lines.is_empty() && !was {
        return asked;
    }
    sqlx::query("LOCK TABLE billing.waiting_work IN SHARE ROW EXCLUSIVE MODE").execute(&mut *tx).await?;
    sqlx::query("DELETE FROM billing.waiting_work").execute(&mut *tx).await?;
    for ((account, cause), (pieces, since, next)) in lines.into_iter().filter(|l| accounts.contains_key(&l.0.0)) {
        sqlx::query("INSERT INTO billing.waiting_work (provider_account_id, cause, pieces, since, next_at) VALUES ($1, $2, $3, $4, $5)")
            .bind(account)
            .bind(cause)
            .bind(pieces)
            .bind(since)
            .bind(next)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    asked
}

/// Has the function that knows the keys look whether somebody entered others since these accounts got notices that wait. It puts
/// them back then. Otherwise nothing but a payment or another notice would do that, and a club can have a quiet day.
async fn compare_keys(app: &App, waits: BTreeSet<Uuid>, until: Instant) -> Result<()> {
    if waits.is_empty() {
        return Ok(());
    }
    let before = Utc::now() - COMPARED;
    let compared: HashMap<String, DateTime<Utc>> = app.files.list_with_times(provider::TRIED.trim_end_matches('/')).await?.into_iter().collect();
    let mut due: Vec<(Option<DateTime<Utc>>, Uuid)> = waits
        .into_iter()
        .map(|id| (compared.get(&format!("{}{id}", provider::TRIED)).copied(), id))
        .filter(|(at, _)| at.is_none_or(|at| at < before))
        .collect();
    // The one that waited longest comes first, so that each has its turn when time runs out.
    due.sort();
    let ids: Vec<Uuid> = due.into_iter().map(|d| d.1).collect();
    let accounts: Vec<(Uuid, String, String, sqlx::types::Json<serde_json::Value>)> = sqlx::query_as(
        "SELECT id, provider, key_name, settings FROM billing.provider_account WHERE id = ANY($1) AND provider <> $2 ORDER BY array_position($1, id)",
    )
    .bind(&ids)
    .bind(provider::PRETEND)
    .fetch_all(&app.pool)
    .await?;
    let failed = futures_util::stream::iter(accounts)
        .take_while(|_| std::future::ready(Instant::now() < until))
        .map(|(id, provider, key_name, settings)| async move {
            let what = provider::What::Notice { headers: HashMap::new(), body: String::new() };
            let look = Ask { id: Uuid::now_v7(), provider_account: id, provider, key_name, settings: settings.0, what };
            let stored = async { app.files.put(&format!("{}{id}.json", provider::KEYS), serde_json::to_vec(&provider::ComparesKeys { look })?).await };
            stored.await.inspect_err(|e: &anyhow::Error| tracing::error!(account = %id, error = %e, "nobody can look whether its keys changed")).is_err()
        })
        .buffer_unordered(AT_ONCE)
        .filter(|failed| std::future::ready(*failed))
        .count()
        .await;
    if failed > 0 {
        return Err(anyhow::anyhow!("for {failed} accounts nobody could look whether their keys changed").into());
    }
    Ok(())
}

/// Sends everything of a club back once that waited when somebody pressed, and of the others with the same key. Returns false when
/// there was no time for all of it.
pub(crate) async fn try_now(app: &App, club: Uuid, pressed: DateTime<Utc>, deadline: Option<Instant>) -> Result<bool> {
    if app.work != Work::Queue || app.place.is_some() || app.team.is_some() || Utc::now() - pressed > PRESS_LASTS {
        return Ok(true);
    }
    let mut db = app.pool.acquire().await?;
    let own: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 ORDER BY id").bind(club).fetch_all(&mut *db).await?;
    let mut same = own.clone();
    for id in own {
        same.extend(same_place(&mut db, id).await?);
    }
    drop(db);
    // Somebody may press again, and what went back a moment ago is being tried.
    let (now, until) = (Utc::now(), until(deadline));
    let all: Vec<Piece> =
        pieces(app).await?.into_iter().filter(|p| same.contains(&p.account) && p.stored < pressed && now - p.stored > provider::TRIED_JUST_NOW).collect();
    each(app, all, until, Does::SendBack).await;
    Ok(Instant::now() < until)
}

/// Payment work that is waiting, in one line for each reason.
#[derive(Clone, Serialize, ToSchema)]
pub struct WaitingWork {
    pub provider_account_id: Uuid,
    /// `refused`: the provider does not accept the key. `signature`: its notices do not match the key. `token_signature`: its notices about stored cards do not match their own key. `token_key`: there are such notices, and no key for them is entered. `full`: too many do not match it, and no more are kept.
    /// `unread`: the provider gives no details of its notices. `unwritten`: Harbor could not save its answers.
    pub cause: String,
    pub text: String,
    /// How many payers are waiting to be charged, or how many notices or answers are waiting.
    pub pieces: i64,
    pub since: DateTime<Utc>,
    /// When Harbor tries again by itself. None when someone has to fix the key first.
    pub next_at: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
struct Row {
    provider_account_id: Uuid,
    provider: String,
    used: bool,
    cause: String,
    pieces: i64,
    since: DateTime<Utc>,
    next_at: Option<DateTime<Utc>>,
}

fn text(cause: &str, provider: &str, used: bool) -> String {
    // Notices about old payments still come for months.
    let name = format!("{}{}", provider::name(provider), if used { "" } else { " (switched off)" });
    match cause {
        "refused" => format!("{name} no longer accepts the key. Harbor can't charge anyone through {name} until the key is fixed."),
        "signature" => format!(
            "Some notices from {name} don't match the key for notices. Check the key for notices. If it's right, someone else sent these and you can ignore them."
        ),
        "token_signature" => format!(
            "Some notices from {name} about stored cards don't match the key for them, which is another one than the key for payment notices. Check the key for stored cards. If it's right, someone else sent these and you can ignore them."
        ),
        "token_key" => format!(
            "{name} sends notices about stored cards, which are signed with a key of their own, and Harbor doesn't have that key. Copy it from the webhook for stored cards at {name} and enter it as token_secret beside the other keys. Harbor then reads these notices. If you have no such webhook, someone else sent these and you can ignore them."
        ),
        "full" => format!(
            "Too many notices for {name} don't match the key for notices, and Harbor has stopped keeping new ones. Check the key. If the key is right, the notices are fake and you can ignore them."
        ),
        "unread" => {
            let keys = if provider == "adyen" { "the key and the key for reports" } else { "the key" };
            format!("Harbor can't get the details of some notices from {name}. Harbor will try again by itself. If this lasts for a day, check {keys}.")
        }
        _ => format!("Harbor couldn't save some answers from {name}. Harbor will try again by itself."),
    }
}

/// What waits at a club, what a person has to do something about first.
pub(super) async fn at(db: &mut PgConnection, club: Uuid) -> Result<Vec<WaitingWork>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT provider_account_id, o.provider, o.state = 'on' AS used, w.cause, w.pieces, w.since, w.next_at FROM billing.waiting_work w JOIN billing.provider_account o ON o.id = w.provider_account_id WHERE o.club_id = $1
         UNION ALL SELECT o.id, o.provider, true, 'refused', (SELECT count(DISTINCT i.account_id) FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id
             WHERE r.club_id = o.club_id AND r.state = 'paused' AND r.refused AND i.state IN ('new', 'invoiced') AND i.total_minor > 0), x.began_at, NULL
           FROM billing.provider_refusal x JOIN billing.provider_account o ON o.id = x.provider_account_id WHERE o.club_id = $1 AND o.state = 'on' AND x.ended_at IS NULL
         ORDER BY 7 NULLS FIRST, 6",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| WaitingWork {
            text: text(&r.cause, &r.provider, r.used),
            provider_account_id: r.provider_account_id,
            cause: r.cause,
            pieces: r.pieces,
            since: r.since,
            next_at: r.next_at,
        })
        .collect())
}

/// Try the waiting payment work of a club again now. This never adds a charge.
/// Only a person who signed in just now can do this.
#[utoipa::path(post, path = "/v1/clubs/{id}/billing/try-now", operation_id = "tryPaymentWorkNow", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = [WaitingWork]), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn now(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<WaitingWork>>> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    caller.proved_person()?;
    let mut db = app.pool.acquire().await?;
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.club WHERE id = $1)").bind(id).fetch_one(&mut *db).await?;
    if !there {
        return Err(Error::not_found("club"));
    }
    app.start(Job::TryAgain { club: id, pressed: Utc::now() }).await?;
    Ok(Json(at(&mut db, id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_back_soon_and_then_less_often() {
        let made = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let (mut stored, mut hours) = (made, Vec::new());
        for _ in 0..7 {
            let at = next(made, stored, QUEUE_ASKS);
            hours.push((at - stored).num_minutes());
            stored = at;
        }
        assert_eq!(hours, [45, 60, 60, 180, 360, 360, 360]);
        // One that waited for the right key for days starts slowly, since it was tried right away.
        assert_eq!(next(made, made + TimeDelta::days(3), QUEUE_ASKS) - made, TimeDelta::days(3) + TimeDelta::hours(6));
    }

    #[test]
    fn a_name_says_when_a_file_was_made() {
        let id = Uuid::now_v7();
        let near = |key: String| (Utc::now() - made(&key).unwrap()).num_seconds() < 5;
        assert!(near(format!("jobs/{id}.json")) && near(format!("notices/unread/x/tidewater/0123456789abcdef-{id}.json")));
        for other in ["jobs/x.json".to_string(), format!("jobs/{}.json", Uuid::new_v4()), format!("jobs/{id}"), "jobs/\u{e9}.json".into()] {
            assert!(made(&other).is_none(), "{other}");
        }
    }
}
