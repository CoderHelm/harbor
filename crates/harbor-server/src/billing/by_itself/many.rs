//! The same decision for many clubs at once: first a look at what it would change, then one save for all of them or none.

use std::collections::{BTreeSet, HashMap};

use super::*;
use crate::auth;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DecideBillingDays {
    pub clubs: Vec<Uuid>,
    /// Whether Harbor bills these clubs every month by itself. Otherwise a person starts each month.
    pub bills: bool,
    /// From 1 to 28. Needed when Harbor bills by itself.
    pub day: Option<i32>,
    /// From 0 to 23, on the clock of each club. Needed when Harbor bills by itself.
    pub hour: Option<i32>,
    /// Clubs that are left out for one of these reasons change as well: `decided`, `no_account` or `refused`.
    #[serde(default)]
    pub also: Vec<String>,
    /// What the look at this change answered as `seen`. The save needs it.
    #[serde(default)]
    pub seen: Option<String>,
}

/// Who bills a club, and when.
#[derive(Serialize, PartialEq, ToSchema)]
pub struct BillingDay {
    pub bills: bool,
    pub day: i32,
    pub hour: i32,
}

#[derive(Serialize, ToSchema)]
pub struct ClubBillingDay {
    pub club_id: Uuid,
    pub club: String,
    pub time_zone: String,
    /// Null when nobody has decided yet.
    pub before: Option<BillingDay>,
    pub after: BillingDay,
    /// When Harbor bills the club next. Null when a person starts each month.
    pub first_at: Option<DateTime<Utc>>,
    /// Billing is paused there, and stays paused.
    pub paused: bool,
    /// The club moved to Harbor, and a person makes its first run.
    pub first_run: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ClubLeftOut {
    pub club_id: Uuid,
    pub club: String,
    /// `same` when nothing would change, `closed`, `other_system` when another system charges the members, `decided` when somebody
    /// decided otherwise, `no_account` without a payment account that is on, or `refused` when the payment provider refuses the club.
    pub why: String,
    pub before: Option<BillingDay>,
}

#[derive(Serialize, ToSchema)]
pub struct BillingDays {
    pub changes: Vec<ClubBillingDay>,
    pub left_out: Vec<ClubLeftOut>,
    /// Send this with the save. It stands for exactly these changes.
    pub seen: String,
}

#[derive(FromRow)]
struct Stands {
    id: Uuid,
    name: String,
    time_zone: String,
    closed: bool,
    account: bool,
    refused: bool,
    there: bool,
    first: bool,
}

/// What each may do at the clubs is asked before anything about them is said.
fn may(caller: &Caller, clubs: &[Uuid]) -> Result<()> {
    for club in clubs {
        for permission in RIGHTS {
            caller.need_at(permission, *club)?;
        }
    }
    Ok(())
}

const RIGHTS: [&str; 3] = ["settings.manage", "billing.write", "billing.read"];

fn person(caller: &Caller) -> Result<()> {
    caller.person()?;
    RIGHTS.iter().try_for_each(|permission| caller.need_any(&[permission]))
}

fn clubs(body: &DecideBillingDays) -> Result<Vec<Uuid>> {
    if body.clubs.is_empty() {
        return Err(Error::invalid("clubs", "Choose at least one club."));
    }
    if body.bills && (body.day.is_none() || body.hour.is_none()) {
        return Err(Error::invalid(if body.day.is_none() { "day" } else { "hour" }, "Choose the day and the hour."));
    }
    if body.also.iter().any(|a| !["decided", "no_account", "refused"].contains(&a.as_str())) {
        return Err(Error::invalid("also", "Choose decided, no_account or refused."));
    }
    Ok(body.clubs.iter().copied().collect::<BTreeSet<_>>().into_iter().collect())
}

impl DecideBillingDays {
    /// The day and the hour of a club stay as they are where a person starts each month.
    fn one(&self) -> DecideByItself {
        let when = |n: Option<i32>| n.filter(|_| self.bills);
        DecideByItself { bills: Some(self.bills), day: when(self.day), hour: when(self.hour), limit_percent: None }
    }
}

/// What would change at each of these clubs, and what would be written for it. It only reads, with one question for all clubs each.
async fn plan(db: &mut PgConnection, ids: &[Uuid], body: &DecideBillingDays) -> Result<(BillingDays, Vec<Decided>)> {
    let rows: Vec<Stands> = sqlx::query_as(
        "SELECT c.id, c.name, c.time_zone, c.state = 'closed' AS closed, EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = c.id AND state = 'on') AS account,
           EXISTS (SELECT 1 FROM billing.provider_refusal r JOIN billing.provider_account a ON a.id = r.provider_account_id WHERE a.club_id = c.id AND a.state = 'on' AND r.ended_at IS NULL) AS refused,
           EXISTS (SELECT 1 FROM platform.run_by WHERE club_id = c.id AND area = 'payments' AND runner = 'there') AS there, billing.first_run_due(c.id) AS first
         FROM platform.club c WHERE c.id = ANY($1) ORDER BY c.name, c.id",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    if rows.len() < ids.len() {
        return Err(Error::not_found("club"));
    }
    let kept: Vec<Kept> = sqlx::query_as(KEPT).bind(ids).fetch_all(&mut *db).await?;
    let mut kept: HashMap<Uuid, Kept> = kept.into_iter().map(|k| (k.club_id, k)).collect();
    let (one, begun) = (body.one(), begun(db, ids).await?);
    let (mut changes, mut left_out, mut decided, mut marked) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for c in rows {
        let (kept, not_yet, zone) = (kept.remove(&c.id), why_not(c.there, c.first), Zone::of_club(&c.time_zone));
        let will = chosen(kept.as_ref(), &one, zone, begun.get(&c.id).map_or(&[], Vec::as_slice))?;
        let before = kept.as_ref().map(|k| BillingDay { bills: k.bills, day: k.day, hour: k.hour });
        let after = BillingDay { bills: will.bills, day: will.day, hour: will.hour };
        let also = |why: &'static str| (!body.also.iter().any(|a| a == why)).then_some(why);
        let why = if c.closed {
            Some("closed")
        } else if not_yet == Some("other_system") {
            Some("other_system")
        } else if before.as_ref() == Some(&after) {
            Some("same")
        } else {
            let decided = before.as_ref().and_then(|_| also("decided"));
            let account = || match (c.account, c.refused) {
                _ if !body.bills => None,
                (false, _) => also("no_account"),
                (true, true) => also("refused"),
                _ => None,
            };
            decided.or_else(account)
        };
        if let Some(why) = why {
            left_out.push(ClubLeftOut { club_id: c.id, club: c.name, why: why.into(), before });
            continue;
        }
        let change = ClubBillingDay {
            club_id: c.id,
            club: c.name,
            time_zone: c.time_zone,
            before,
            first_at: after.bills.then_some(will.next_at),
            after,
            paused: kept.as_ref().is_some_and(|k| k.paused_at.is_some()),
            first_run: not_yet == Some("first_run"),
        };
        marked.push(json!([c.id, kept.as_ref().map_or(0, |k| k.version), change.after, change.first_at, change.paused, change.first_run]));
        changes.push(change);
        decided.push(Decided { club: c.id, zone, before: kept, to: will });
    }
    let mut seen = auth::hash(&serde_json::to_string(&marked)?);
    seen.truncate(24);
    Ok((BillingDays { changes, left_out, seen }, decided))
}

/// See at which clubs a decision about the monthly billing would change something, when each would be billed first, and which are
/// left out and why. Nothing is saved.
#[utoipa::path(post, path = "/v1/billing/by-itself/look", operation_id = "lookAtBillingDays", tag = "Billing", request_body = DecideBillingDays,
    responses((status = 200, body = BillingDays), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn look(State(app): State<App>, caller: Caller, body: Sent<DecideBillingDays>) -> Result<Json<BillingDays>> {
    person(&caller)?;
    let Json(body) = body?;
    let clubs = clubs(&body)?;
    may(&caller, &clubs)?;
    Ok(Json(plan(&mut *app.pool.acquire().await?, &clubs, &body).await?.0))
}

/// Decide for many clubs at once whether Harbor bills them every month by itself, and on which day. All of them change or none. Needs a
/// person who signed in within the last ten minutes, with the rights at every club that is named, and what the look answered as `seen`.
#[utoipa::path(post, path = "/v1/billing/by-itself", operation_id = "decideBillingDays", tag = "Billing", request_body = DecideBillingDays,
    responses((status = 200, body = BillingDays), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn set(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<DecideBillingDays>) -> Result<Answer> {
    person(&caller)?;
    caller.proved_person()?;
    let Json(body) = body?;
    let clubs = clubs(&body)?;
    may(&caller, &clubs)?;
    let mut change = begin_change!(app, caller, headers, body, "decideBillingDays");
    let tx = &mut change.tx;
    not_long(tx).await?;
    hold(tx, &clubs).await?;
    let (plan, decided) = plan(tx, &clubs, &body).await?;
    if plan.changes.is_empty() {
        return Err(Error::conflict("Nothing changes at these clubs."));
    }
    if body.seen.as_deref() != Some(&plan.seen) {
        return Err(Error::because(409, "look_first", "Something changed at these clubs since you looked. Look at it again before you save it."));
    }
    write(tx, &decided, None, &caller.actor(), Some(Uuid::now_v7())).await?;
    let answer = Answer::new(StatusCode::OK, 1, &plan)?;
    change.finish(&app, answer).await
}
