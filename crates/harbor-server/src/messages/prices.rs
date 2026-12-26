//! What members hear about their next price. A price that was planned while nobody was written to waits until a person
//! says so, as many people would hear of old decisions on one day. One planned after that goes by itself.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::prepare::live;
use super::remind::{SENDING, first_time};
use crate::access::Club;
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships;

const KIND: &str = "price_will_change";
/// So many are named. The rest are counted.
const NAMED: usize = 100;

#[derive(FromRow)]
struct Found {
    id: Uuid,
    club_id: Uuid,
    payer: String,
    price_days: i32,
    today: NaiveDate,
    /// From when on this club sends this message.
    sends: DateTime<Utc>,
    old_prices: Option<bool>,
    old_prices_at: Option<DateTime<Utc>>,
    /// When another system last told Harbor a price of it.
    brought_at: Option<DateTime<Utc>>,
}

struct Next {
    of: Found,
    /// The first day a message about it may go.
    due: NaiveDate,
    on: NaiveDate,
    now_minor: i64,
    next_minor: i64,
    currency: String,
    known_at: Option<DateTime<Utc>>,
}

#[derive(PartialEq, Eq, Debug)]
enum Goes {
    ByItself,
    /// Waits for a person.
    Asks,
    Never,
}

/// An answer counts for what was known when it was given.
fn goes(known: Option<DateTime<Utc>>, brought: Option<DateTime<Utc>>, sends: DateTime<Utc>, said: Option<(bool, DateTime<Utc>)>) -> Goes {
    if known.is_some_and(|k| k >= sends) {
        return Goes::ByItself;
    }
    let since = known.or(brought).map_or(sends, |k| k.max(sends));
    match said.filter(|s| s.1 >= since) {
        Some((true, _)) => Goes::ByItself,
        Some((false, _)) => Goes::Never,
        None => Goes::Asks,
    }
}
impl Next {
    fn goes(&self) -> Goes {
        goes(self.known_at, self.of.brought_at, self.of.sends, self.of.old_prices.zip(self.of.old_prices_at))
    }
}

/// Memberships that may have another price soon enough to be written about.
const SOON: &str = "(EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = m.id AND c.state = 'scheduled' AND c.effective_on BETWEEN s.today + 1 AND s.today + s.price_days)
     OR EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.ends_on BETWEEN s.today AND s.today + s.price_days - 1)
     OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = m.id
       AND (b.starts_on BETWEEN s.today + 1 AND s.today + s.price_days OR b.ends_on BETWEEN s.today AND s.today + s.price_days - 1)))
   AND $2::uuid[] IS NULL";
/// Those that may have one on any day, planned before the club sent this message and not answered yet.
const OLD: &str = "((s.old_prices_at IS NULL OR s.old_prices_at < greatest(s.sends_from, k.on_since)) AND (
       EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = m.id AND c.state = 'scheduled' AND c.made_at < greatest(s.sends_from, k.on_since))
       OR EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.ends_on >= s.today))
     OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = m.id AND (b.starts_on > s.today OR b.ends_on >= s.today) AND (s.old_prices_at IS NULL OR b.updated_at > s.old_prices_at OR s.old_prices_at < greatest(s.sends_from, k.on_since))))
   AND ($2::uuid[] IS NULL OR s.club_id = ANY($2))";

/// The next price of up to 500 memberships after this one, and the last that was looked at. A new plan brings its price
/// along and has a message of its own.
async fn next_prices(db: &mut PgConnection, which: &str, clubs: Option<&[Uuid]>, after: Uuid) -> Result<Option<(Uuid, Vec<Next>)>> {
    let some: Vec<Found> = sqlx::query_as(crate::db::fixed(format!(
        "{SENDING} SELECT m.id, m.club_id, coalesce(p.first_name || ' ' || p.last_name, o.name, '') AS payer, s.price_days, s.today, greatest(s.sends_from, k.on_since) AS sends,
           s.old_prices, s.old_prices_at, (SELECT max(b.updated_at) FROM memberships.brought_price b WHERE b.membership_id = m.id) AS brought_at
         FROM memberships.membership m JOIN sending s ON s.club_id = m.club_id JOIN billing.account a ON a.id = m.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company o ON o.id = a.company_id LEFT JOIN messages.kind_rule k ON k.kind = '{KIND}'
         WHERE m.id > $1 AND m.state <> 'ended' AND {which} ORDER BY m.id LIMIT 500"
    )))
    .bind(after)
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    let Some(last) = some.last().map(|f| f.id) else { return Ok(None) };
    let ids: Vec<Uuid> = some.iter().map(|f| f.id).collect();
    let mut prices: HashMap<Uuid, _> = Box::pin(memberships::prices(db, &ids)).await?.into_iter().collect();
    let mut out = Vec::new();
    for of in some {
        let prices = match prices.remove(&of.id) {
            Some(Ok(prices)) => prices,
            Some(Err(e)) => {
                tracing::error!(error = %e, membership = %of.id, "nobody was told of its next price");
                continue;
            }
            None => continue,
        };
        if let [now, next, ..] = prices.as_slice()
            && now.plan_id == next.plan_id
        {
            out.push(Next {
                due: next.on - Days::new(of.price_days.unsigned_abs().into()),
                on: next.on,
                now_minor: now.amount_minor,
                next_minor: next.amount_minor,
                currency: next.currency.clone(),
                known_at: next.known_at,
                of,
            });
        }
    }
    Ok(Some((last, out)))
}

/// Tells members of the next price, also when a price for a while ends. One decided late is written about at once.
pub(super) async fn run(app: &App, actor: &Value) -> Result<()> {
    let mut after = Uuid::nil();
    loop {
        let mut tx = app.pool.begin().await?;
        let Some((last, all)) = next_prices(&mut tx, SOON, None, after).await? else { return Ok(()) };
        after = last;
        for n in all {
            if n.of.today >= n.due && n.goes() == Goes::ByItself && first_time(&mut tx, KIND, n.of.id, &n.on.to_string()).await? {
                event(&mut tx, actor, "membership.price_changes_soon", ("membership", n.of.id), 1, json!({ "club_id": n.of.club_id })).await?;
            }
        }
        tx.commit().await?;
    }
}

/// What waits for a person at these clubs, by the day of the price. None is every club.
async fn asks(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Vec<Next>> {
    let mut found: Vec<Next> = Vec::new();
    let mut after = Uuid::nil();
    while let Some((last, all)) = next_prices(db, OLD, clubs, after).await? {
        after = last;
        let ids: Vec<Uuid> = all.iter().map(|n| n.of.id).collect();
        let told: HashSet<(Uuid, String)> = sqlx::query_as("SELECT subject_id, due FROM messages.reminded WHERE kind = $1 AND subject_id = ANY($2)")
            .bind(KIND)
            .bind(ids)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
        found.extend(all.into_iter().filter(|n| n.goes() == Goes::Asks && !told.contains(&(n.of.id, n.on.to_string()))));
    }
    found.sort_by_key(|n| (n.on, n.of.id));
    Ok(found)
}

pub(super) async fn loading(db: &mut PgConnection) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.import_batch WHERE state = 'loading')").fetch_one(db).await?)
}

#[derive(Serialize, ToSchema)]
pub struct WaitingPrice {
    pub membership_id: Uuid,
    /// Who pays for it.
    pub payer: String,
    pub now_minor: i64,
    pub next_minor: i64,
    pub currency: String,
    /// The day the price changes.
    pub changes_on: NaiveDate,
    /// The day the message goes, once somebody said so.
    pub goes_on: NaiveDate,
}

/// Messages about coming prices that wait for a person at one club.
#[derive(Serialize, ToSchema)]
pub struct WaitingPrices {
    pub club_id: Uuid,
    pub club: String,
    pub count: i64,
    /// How many of them go at once.
    pub at_once: i64,
    /// Days ahead that this club writes about a new price.
    pub price_days: i32,
    /// The first hundred, by the day they go.
    pub prices: Vec<WaitingPrice>,
    /// Send both back with the answer.
    pub seen_at: DateTime<Utc>,
    pub version: i32,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct WaitingAt {
    /// Empty is every club you may send for.
    pub club_id: Option<Uuid>,
}

/// Messages about prices that were planned before a club sent this message. They wait until a person says whether to send
/// them. A price planned later is written about by itself. Clubs where nothing waits are left out.
#[utoipa::path(get, path = "/v1/message-rules/waiting-prices", operation_id = "listWaitingPrices", tag = "Messages", params(WaitingAt), responses((status = 200, body = Vec<WaitingPrices>)))]
pub async fn waiting(State(app): State<App>, caller: Caller, Query(q): Query<WaitingAt>) -> Result<Json<Vec<WaitingPrices>>> {
    let clubs = match q.club_id {
        Some(id) => {
            caller.need_at("messages.send", id)?;
            Some(vec![id])
        }
        None => caller.clubs("messages.send")?,
    };
    let mut tx = app.pool.begin().await?;
    // While records are moved in, more of them may come than anybody saw.
    if loading(&mut tx).await? || !live(&mut tx).await?.iter().any(|k| k.key == KIND && k.on) {
        return Ok(Json(vec![]));
    }
    let (seen_at,): (DateTime<Utc>,) = sqlx::query_as("SELECT now()").fetch_one(&mut *tx).await?;
    let found = asks(&mut tx, clubs.as_deref()).await?;
    let mut out: Vec<WaitingPrices> = Vec::new();
    for n in found {
        let at = match out.iter().position(|w| w.club_id == n.of.club_id) {
            Some(at) => at,
            None => {
                let (club, version): (String, i32) =
                    sqlx::query_as("SELECT c.name, r.version FROM platform.club c JOIN messages.club_rule r ON r.club_id = c.id WHERE c.id = $1")
                        .bind(n.of.club_id)
                        .fetch_one(&mut *tx)
                        .await?;
                out.push(WaitingPrices { club_id: n.of.club_id, club, count: 0, at_once: 0, price_days: n.of.price_days, prices: vec![], seen_at, version });
                out.len() - 1
            }
        };
        let w = &mut out[at];
        w.count += 1;
        w.at_once += i64::from(n.due <= n.of.today);
        if w.prices.len() < NAMED {
            w.prices.push(WaitingPrice {
                membership_id: n.of.id,
                goes_on: n.due.max(n.of.today),
                changes_on: n.on,
                now_minor: n.now_minor,
                next_minor: n.next_minor,
                currency: n.currency,
                payer: n.of.payer,
            });
        }
    }
    out.sort_by(|a, b| a.club.cmp(&b.club));
    Ok(Json(out))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PricesAnswer {
    pub club_id: Uuid,
    /// Whether to write about them. Without it they are never written about.
    pub send: bool,
    /// From the list you looked at. What came after it is asked about again.
    pub seen_at: DateTime<Utc>,
    pub version: i32,
}

/// Say whether members hear about the prices that wait. Each message goes as many days ahead as the club writes, and at
/// once where that day has passed. Only a person who is signed in can say it.
#[utoipa::path(post, path = "/v1/message-rules/waiting-prices", operation_id = "answerWaitingPrices", tag = "Messages", request_body = PricesAnswer,
    responses((status = 200, body = PricesAnswer), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn answer(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<PricesAnswer>) -> Result<Answer> {
    caller.need_any(&["messages.send"])?;
    let Json(mut body) = body?;
    caller.need_at("messages.send", body.club_id)?;
    let Caller::Staff { .. } = &caller else {
        return Err(Error::forbidden("Only someone who is signed in can do this. A key cannot."));
    };
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/message-rules/waiting-prices");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    if loading(tx).await? {
        return Err(Error::conflict("Records are being moved in right now. Answer once that has finished."));
    }
    if !body.send {
        // Kept for each price, so that a yes about others later does not bring them back.
        for n in asks(tx, Some(&[body.club_id])).await? {
            if n.known_at.or(n.of.brought_at).is_none_or(|k| k <= body.seen_at) {
                first_time(tx, KIND, n.of.id, &n.on.to_string()).await?;
            }
        }
    }
    let saved: Option<(i32,)> = sqlx::query_as(
        "UPDATE messages.club_rule SET old_prices = $2, old_prices_at = least($3, now()), version = version + 1, updated_at = now() WHERE club_id = $1 AND version = $4 AND sends_from <= now() RETURNING version",
    )
    .bind(body.club_id)
    .bind(body.send)
    .bind(body.seen_at)
    .bind(body.version)
    .fetch_optional(&mut **tx)
    .await?;
    let (version,) = saved.ok_or_else(Error::stale)?;
    body.version = version;
    let (actor, at) = (caller.actor(), ("club", body.club_id));
    let did = if body.send { "old_prices.sent" } else { "old_prices.left" };
    audit(tx, &actor, did, at, None, None, Some(json!({ "seen_at": body.seen_at }))).await?;
    event(tx, &actor, "message_rules.changed", at, version, json!({})).await?;
    let answer = change.finish(&app, Answer::new(StatusCode::OK, version, &body)?).await?;
    if body.send {
        app.start(Job::Remind).await?;
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_price_waits_and_an_answer_counts_for_what_was_known() {
        let at = |minute: i64| DateTime::from_timestamp(minute * 60, 0).unwrap();
        let sends = at(10);
        assert_eq!(goes(Some(at(10)), None, sends, None), Goes::ByItself);
        assert_eq!(goes(Some(at(11)), None, sends, Some((false, at(12)))), Goes::ByItself);
        assert_eq!(goes(Some(at(9)), None, sends, None), Goes::Asks);
        assert_eq!(goes(Some(at(9)), None, sends, Some((true, at(12)))), Goes::ByItself);
        assert_eq!(goes(Some(at(9)), None, sends, Some((false, at(12)))), Goes::Never);
        // The club stopped and began again after the answer.
        assert_eq!(goes(Some(at(9)), None, sends, Some((true, at(8)))), Goes::Asks);
        // One from another system waits whenever it came, and the answer before it does not count.
        assert_eq!(goes(None, Some(at(20)), sends, None), Goes::Asks);
        assert_eq!(goes(None, Some(at(20)), sends, Some((true, at(12)))), Goes::Asks);
        assert_eq!(goes(None, Some(at(20)), sends, Some((true, at(21)))), Goes::ByItself);
        assert_eq!(goes(None, None, sends, None), Goes::Asks);
    }
}
