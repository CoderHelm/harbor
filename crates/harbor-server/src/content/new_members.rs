//! Prices for new members after a move: a draft for each plan and club that has members and no
//! published price, taken from what its members pay.
//!
//! Nothing is sold at a draft. Members keep the price they came with, whatever is published here.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::draft::{answer, cannot_answer, insert};
use super::publish::{alone, costs, go};
use super::{STORED, Status, Stored, by_code, covers, drafts, hold, ids_in, kind_of, names, reach, sees, stored, title};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

/// How many of the newest members are asked for the price of today, and for how long somebody is new.
const NEWEST: i64 = 5;
const NEW_DAYS: i32 = 180;

/// A plan at a club where it is sold.
#[derive(FromRow)]
struct Pair {
    plan_id: Uuid,
    plan: String,
    billing_cadence: String,
    club_id: Uuid,
    club: String,
    currency: String,
    members: i64,
    /// Whether a price in the club's currency is in effect or set for a later day.
    published: bool,
    /// The record an import wrote for it once. It has no draft any more when somebody threw that away.
    item_id: Option<Uuid>,
    has_draft: bool,
}

impl Pair {
    fn wanted(&self) -> bool {
        self.members > 0 && !self.published
    }
    fn thrown_away(&self) -> bool {
        self.item_id.is_some() && !self.has_draft
    }
}

async fn pairs(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Vec<Pair>> {
    Ok(sqlx::query_as(
        "WITH club AS (SELECT id, name, currency::text AS currency, (now() AT TIME ZONE time_zone)::date AS today FROM platform.club WHERE state <> 'closed' AND ($1::uuid[] IS NULL OR id = ANY($1))),
           offered AS (SELECT * FROM (
             SELECT v.item_id, v.kind, v.body, v.clubs, v.retires, c.id AS club_id, c.currency, c.today, coalesce(v.starts_on > c.today, false) AS later,
               row_number() OVER (PARTITION BY v.item_id, c.id, coalesce(v.starts_on > c.today, false) ORDER BY v.starts_on DESC NULLS LAST, v.number DESC) AS place
             FROM catalog.standing_version v CROSS JOIN club c WHERE v.kind IN ('plan', 'price')) s
             WHERE (later OR place = 1) AND NOT retires AND (clubs = '{}' OR club_id = ANY(clubs))),
           price AS (SELECT DISTINCT body ->> 'product' AS product, club_id FROM offered
             WHERE kind = 'price' AND body -> 'amount' ->> 'currency' = currency AND (body ->> 'ends_on' IS NULL OR (body ->> 'ends_on')::date >= today)),
           sold AS (SELECT DISTINCT item_id, club_id FROM offered WHERE kind = 'plan'),
           held AS (SELECT plan_id, club_id, count(*) AS members FROM memberships.membership WHERE state <> 'ended' AND void_from IS NULL GROUP BY 1, 2)
         SELECT p.id AS plan_id, p.name AS plan, p.billing_cadence, c.id AS club_id, c.name AS club, c.currency, coalesce(h.members, 0) AS members,
           price.product IS NOT NULL AS published, w.item_id, d.item_id IS NOT NULL AS has_draft
         FROM sold JOIN catalog.plan p ON p.id = sold.item_id JOIN club c ON c.id = sold.club_id
         LEFT JOIN held h ON h.plan_id = p.id AND h.club_id = c.id
         LEFT JOIN price ON price.product = p.id::text AND price.club_id = c.id
         LEFT JOIN catalog.price_from_import w ON w.plan_id = p.id AND w.club_id = c.id
         LEFT JOIN catalog.draft d ON d.item_id = w.item_id
         ORDER BY lower(p.name), p.id, lower(c.name), c.id",
    )
    .bind(clubs)
    .fetch_all(db)
    .await?)
}

/// How many members of a plan at a club pay one amount.
#[derive(FromRow)]
struct Pays {
    plan_id: Uuid,
    club_id: Uuid,
    currency: String,
    amount_minor: i64,
    members: i64,
    /// How many of them are among the newest members.
    newest: i64,
    /// Where the newest of them stands. 1 is the last to join.
    place: i64,
}

async fn pays(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Vec<Pays>> {
    // Somebody who pays nothing is no example for a price, so only those who pay are counted off.
    Ok(sqlx::query_as(
        "WITH paid AS (
           SELECT m.id, m.plan_id, m.club_id, m.starts_on, a.currency::text AS currency, p.amount_minor, c.today
           FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
           JOIN (SELECT id, (now() AT TIME ZONE time_zone)::date AS today FROM platform.club) c ON c.id = m.club_id
           JOIN LATERAL (SELECT amount_minor FROM (
             SELECT starts_on, 0 AS dated, amount_minor FROM memberships.membership_price_line WHERE membership_id = m.id AND NOT for_a_while AND starts_on <= greatest(c.today, m.starts_on)
             UNION ALL SELECT starts_on, 1, amount_minor FROM memberships.brought_price WHERE membership_id = m.id AND ends_on IS NULL AND starts_on <= c.today) l
             ORDER BY starts_on DESC, dated DESC LIMIT 1) p ON true
           WHERE m.state <> 'ended' AND m.void_from IS NULL AND ($1::uuid[] IS NULL OR m.club_id = ANY($1))),
         placed AS (SELECT *, row_number() OVER (PARTITION BY plan_id, club_id, currency, amount_minor > 0 ORDER BY starts_on DESC, id DESC) AS place FROM paid)
         SELECT plan_id, club_id, currency, amount_minor, count(*) AS members, count(*) FILTER (WHERE place <= $2 AND starts_on > today - $3) AS newest, min(place) AS place
         FROM placed GROUP BY plan_id, club_id, currency, amount_minor",
    )
    .bind(clubs)
    .bind(NEWEST)
    .bind(NEW_DAYS)
    .fetch_all(db)
    .await?)
}

/// Where the number of a draft comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PriceSource {
    pub amount_minor: i64,
    /// `newest` is what most of the last members to join pay, and `most` what most members pay.
    pub from: String,
    /// How many of them pay it.
    pub members: i64,
    pub of: i64,
}

/// What a new member would pay, going by the members there are. One new member alone may have been
/// given a price of their own, so it takes two of the newest to agree.
fn source(pays: &[&Pays], currency: &str) -> Option<PriceSource> {
    let own: Vec<&&Pays> = pays.iter().filter(|p| p.currency == currency && p.amount_minor > 0).collect();
    let made = |p: &Pays, from: &str, members, of| PriceSource { amount_minor: p.amount_minor, from: from.into(), members, of };
    if let Some(p) = own.iter().filter(|p| p.newest > 1).max_by_key(|p| (p.newest, Reverse(p.place))) {
        return Some(made(p, "newest", p.newest, own.iter().map(|p| p.newest).sum()));
    }
    let p = own.iter().max_by_key(|p| (p.members, Reverse(p.place)))?;
    Some(made(p, "most", p.members, pays.iter().map(|p| p.members).sum()))
}

fn here<'a>(all: &'a [Pays], pair: &Pair) -> Vec<&'a Pays> {
    all.iter().filter(|p| p.plan_id == pair.plan_id && p.club_id == pair.club_id).collect()
}

/// A draft that nobody has changed, approved, asked about or put in a release.
const UNTOUCHED: &str =
    "d.asked IS NULL AND d.release_id IS NULL AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements(d.writers) w WHERE w ->> 'kind' <> 'import')
   AND NOT EXISTS (SELECT 1 FROM catalog.approval a WHERE a.item_id = d.item_id)";

/// Writes a draft for each plan and club with members and no published price, and gives how many were written
/// or got another number. What somebody changed, approved or threw away since an earlier import is left as it is.
pub(crate) async fn write_new_member_prices(tx: &mut PgConnection, actor: &Value, import: Uuid) -> Result<usize> {
    alone(tx).await?;
    let (all, paid) = (pairs(tx, None).await?, pays(tx, None).await?);
    let kinds = by_code(tx).await?;
    let kind = kind_of(&kinds, "price")?;
    let mut written = 0;
    for pair in all.iter().filter(|p| p.wanted() && !p.thrown_away()) {
        let Some(found) = source(&here(&paid, pair), &pair.currency) else { continue };
        let body = json!({ "product": pair.plan_id, "amount": { "amount_minor": found.amount_minor, "currency": pair.currency }, "clubs": [pair.club_id] });
        let values = body.as_object().cloned().unwrap_or_default();
        let title = title(kind, &values, &names(tx, &ids_in(&values)).await?);
        let item = match pair.item_id {
            Some(item) => {
                let sql = format!(
                    "UPDATE catalog.draft d SET title = $2, body = $3, version = version + 1, updated_at = now() WHERE item_id = $1 AND (body, title) IS DISTINCT FROM ($3, $2) AND {UNTOUCHED}"
                );
                if sqlx::query(fixed(sql)).bind(item).bind(&title).bind(&body).execute(&mut *tx).await?.rows_affected() == 0 {
                    continue;
                }
                item
            }
            None => {
                let item = Uuid::now_v7();
                sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, 'price')").bind(item).execute(&mut *tx).await?;
                insert(tx, item, &title, &values, false, None, None, &json!({ "kind": "import", "name": "Import" })).await?;
                sqlx::query("INSERT INTO catalog.price_from_import (plan_id, club_id, item_id) VALUES ($1, $2, $3)")
                    .bind(pair.plan_id)
                    .bind(pair.club_id)
                    .bind(item)
                    .execute(&mut *tx)
                    .await?;
                item
            }
        };
        if let Some(draft) = stored(tx, item, false).await? {
            let said = costs(&draft, json!({ "kind": "price", "title": title, "part_of": import }));
            audit(tx, actor, "price.taken_from_members", ("content", item), None, None, Some(said)).await?;
        }
        written += 1;
    }
    tidy(tx).await?;
    Ok(written)
}

/// Takes away untouched drafts that nobody needs any more, such as one for a plan that got its price another way.
pub(super) async fn tidy(tx: &mut PgConnection) -> Result<()> {
    let sql = format!("SELECT d.item_id FROM catalog.price_from_import w JOIN catalog.draft d ON d.item_id = w.item_id WHERE {UNTOUCHED}");
    let untouched: Vec<Uuid> = sqlx::query_scalar(fixed(sql)).fetch_all(&mut *tx).await?;
    if untouched.is_empty() {
        return Ok(());
    }
    let wanted: Vec<Uuid> = pairs(tx, None).await?.iter().filter(|p| p.wanted()).filter_map(|p| p.item_id).collect();
    let gone: Vec<Uuid> = untouched.into_iter().filter(|i| !wanted.contains(i)).collect();
    // Without its line a later import may write one again, should the plan be without a price then.
    sqlx::query("DELETE FROM catalog.price_from_import WHERE item_id = ANY($1)").bind(&gone).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM catalog.draft WHERE item_id = ANY($1)").bind(&gone).execute(&mut *tx).await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlanWithoutPrice {
    pub plan_id: Uuid,
    pub plan: String,
    /// The names of the clubs where it has members and no published price.
    pub clubs: Vec<String>,
}

/// How far the prices for new members are, for a page that lists the steps of a move.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NewMemberPricesStep {
    /// Such as "Prices for new members: 14 of 16 published."
    pub text: String,
    pub published: i64,
    /// Plans with members, counted once for each club.
    pub total: i64,
    /// Whether each of them has a price, or had its draft thrown away on purpose.
    pub done: bool,
    pub without: Vec<PlanWithoutPrice>,
    /// What to say before a switch. Missing when every plan has its price. It is no reason to stop.
    pub warning: Option<String>,
    /// The page to do it on.
    pub page: String,
}

fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

fn step_of(all: &[Pair]) -> NewMemberPricesStep {
    let held: Vec<&Pair> = all.iter().filter(|p| p.members > 0).collect();
    let published = held.iter().filter(|p| p.published).count();
    let mut without: Vec<PlanWithoutPrice> = Vec::new();
    for p in held.iter().filter(|p| !p.published) {
        match without.last_mut().filter(|w| w.plan_id == p.plan_id) {
            Some(w) => w.clubs.push(p.club.clone()),
            None => without.push(PlanWithoutPrice { plan_id: p.plan_id, plan: p.plan.clone(), clubs: vec![p.club.clone()] }),
        }
    }
    let named: Vec<String> = without
        .iter()
        .map(|w| if held.iter().any(|p| p.plan_id == w.plan_id && p.published) { format!("{} at {}", w.plan, listed(&w.clubs)) } else { w.plan.clone() })
        .collect();
    NewMemberPricesStep {
        text: match held.len() {
            0 => "Prices for new members: no plan has members yet.".into(),
            n => format!("Prices for new members: {published} of {n} published."),
        },
        published: published as i64,
        total: held.len() as i64,
        done: !held.is_empty() && held.iter().all(|p| p.published || p.thrown_away()),
        warning: (!named.is_empty()).then(|| format!("Nobody can join on a plan without a published price. Still without one: {}.", named.join("; "))),
        without,
        page: "/prices/new-members".into(),
    }
}

/// How far the prices for new members are at these clubs. None is every club.
pub async fn new_member_prices_step(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<NewMemberPricesStep> {
    Ok(step_of(&pairs(db, clubs).await?))
}

#[derive(Serialize, ToSchema)]
pub struct PaidByOthers {
    pub amount_minor: i64,
    pub currency: String,
    pub members: i64,
}

/// A draft price that nobody can buy at yet.
#[derive(Serialize, ToSchema)]
pub struct NewMemberPrice {
    pub id: Uuid,
    /// The version of the draft, to send back when you change or publish it.
    pub version: i32,
    pub plan_id: Uuid,
    pub plan: String,
    pub billing_cadence: String,
    pub club_id: Uuid,
    pub club: String,
    pub amount_minor: i64,
    pub currency: String,
    pub status: Status,
    /// Where the number came from. Missing when nobody pays for the plan in this currency any more.
    pub source: Option<PriceSource>,
    pub members: i64,
    /// What the members who do not pay this amount pay, the most common first. Ten at most.
    pub others: Vec<PaidByOthers>,
    /// How many do not pay this amount.
    pub pay_else: i64,
    /// Who changed it last, when somebody has.
    pub changed_by: Option<String>,
    pub may_change: bool,
    /// Why you cannot publish it, in words. Missing when you can.
    pub not_publish: Option<String>,
}

/// A plan with members at a club, and no price and no draft for it.
#[derive(Serialize, ToSchema)]
pub struct NoPriceYet {
    pub plan_id: Uuid,
    pub plan: String,
    pub club_id: Uuid,
    pub club: String,
    pub members: i64,
    pub why: String,
}

#[derive(Serialize, ToSchema)]
pub struct NewMemberPrices {
    pub step: NewMemberPricesStep,
    pub prices: Vec<NewMemberPrice>,
    pub no_draft: Vec<NoPriceYet>,
    /// Plans for sale that have neither members nor a price, so there was no number to take.
    pub no_members: Vec<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NewMembersAtClub {
    /// Leave out for every club you look after.
    pub club_id: Option<Uuid>,
}

/// The clubs that were asked for, as far as the caller sees them.
fn asked(caller: &Caller, club: Option<Uuid>) -> Result<Option<Vec<Uuid>>> {
    let mine = drafts(caller)?;
    match club {
        Some(c) if mine.as_ref().is_some_and(|m| !m.contains(&c)) => Err(Error::not_found("club")),
        Some(c) => Ok(Some(vec![c])),
        None => Ok(mine),
    }
}

async fn view(db: &mut PgConnection, caller: &Caller, clubs: Option<&[Uuid]>) -> Result<NewMemberPrices> {
    let (all, paid) = (pairs(db, clubs).await?, pays(db, clubs).await?);
    let items: Vec<Uuid> = all.iter().filter(|p| p.wanted()).filter_map(|p| p.item_id).collect();
    let sql = format!("{STORED} WHERE d.item_id = ANY($1)");
    let found: Vec<Stored> = sqlx::query_as(fixed(sql)).bind(&items).fetch_all(&mut *db).await?;
    let (mut prices, mut no_draft) = (Vec::new(), Vec::new());
    for pair in all.iter().filter(|p| p.wanted()) {
        let paid = here(&paid, pair);
        let source = source(&paid, &pair.currency);
        let Some(d) = found.iter().find(|d| Some(d.item_id) == pair.item_id) else {
            let why = match (&source, pair.thrown_away()) {
                (_, true) => "Somebody threw its draft away, or took its price away.".into(),
                (None, _) => format!("No member pays for it in {}, so there was no number to take.", pair.currency),
                _ => "It had no members when data was last brought in.".into(),
            };
            no_draft.push(NoPriceYet {
                plan_id: pair.plan_id,
                plan: pair.plan.clone(),
                club_id: pair.club_id,
                club: pair.club.clone(),
                members: pair.members,
                why,
            });
            continue;
        };
        let amount = d.body.get("amount").cloned().unwrap_or(Value::Null);
        let (amount_minor, currency) = (amount["amount_minor"].as_i64().unwrap_or(0), amount["currency"].as_str().unwrap_or(&pair.currency).to_string());
        let mut others: Vec<PaidByOthers> = paid
            .iter()
            .filter(|p| p.amount_minor != amount_minor || p.currency != currency)
            .map(|p| PaidByOthers { amount_minor: p.amount_minor, currency: p.currency.clone(), members: p.members })
            .collect();
        others.sort_by_key(|o| (Reverse(o.members), o.amount_minor));
        let pay_else = others.iter().map(|o| o.members).sum();
        others.truncate(10);
        prices.push(NewMemberPrice {
            id: d.item_id,
            version: d.version,
            plan_id: pair.plan_id,
            plan: pair.plan.clone(),
            billing_cadence: pair.billing_cadence.clone(),
            club_id: pair.club_id,
            club: pair.club.clone(),
            amount_minor,
            currency,
            status: d.status(),
            source,
            members: pair.members,
            others,
            pay_else,
            changed_by: d.writers.last().filter(|w| w.kind != "import").map(|w| w.name.clone()),
            may_change: covers(caller, "content.write", &d.clubs()).is_ok(),
            not_publish: cannot_publish(caller, d),
        });
    }
    let mut plans: BTreeMap<(String, Uuid), (String, bool)> = BTreeMap::new();
    for p in &all {
        let known = plans.entry((p.plan.to_lowercase(), p.plan_id)).or_insert_with(|| (p.plan.clone(), false));
        known.1 |= p.members > 0 || p.published;
    }
    let no_members = plans.into_values().filter(|p| !p.1).map(|p| p.0).collect();
    Ok(NewMemberPrices { step: step_of(&all), prices, no_draft, no_members })
}

/// Why the caller cannot publish this draft with one press, which is also their approval of it.
fn cannot_publish(caller: &Caller, d: &Stored) -> Option<String> {
    if d.release_id.is_some() {
        return Some("It is in a release and goes out with that.".into());
    }
    if d.status() == Status::Approved {
        return covers(caller, "content.publish", &d.clubs()).err().map(|e| e.to_string());
    }
    if d.status() == Status::SentBack {
        return Some("Somebody sent it back. Change it first.".into());
    }
    cannot_answer(caller, d)
}

/// The draft prices for new members, with where each number comes from.
#[utoipa::path(get, path = "/v1/prices-for-new-members", operation_id = "listPricesForNewMembers", tag = "Content", params(NewMembersAtClub),
    responses((status = 200, body = NewMemberPrices), (status = 404, body = Problem)))]
pub async fn new_member_prices(State(app): State<App>, caller: Caller, Query(q): Query<NewMembersAtClub>) -> Result<Json<NewMemberPrices>> {
    let clubs = asked(&caller, q.club_id)?;
    Ok(Json(view(&mut *app.pool.acquire().await?, &caller, clubs.as_deref()).await?))
}

/// How many plans have a price for new members, in words and numbers, and which have none.
#[utoipa::path(get, path = "/v1/prices-for-new-members/step", operation_id = "readPricesForNewMembersStep", tag = "Content", params(NewMembersAtClub),
    responses((status = 200, body = NewMemberPricesStep), (status = 404, body = Problem)))]
pub async fn read_new_member_prices_step(State(app): State<App>, caller: Caller, Query(q): Query<NewMembersAtClub>) -> Result<Json<NewMemberPricesStep>> {
    let clubs = asked(&caller, q.club_id)?;
    Ok(Json(new_member_prices_step(&mut *app.pool.acquire().await?, clubs.as_deref()).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DraftLookedAt {
    pub id: Uuid,
    /// The version you looked at. A draft that changed since is not published.
    pub version: i32,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PublishNewMemberPrices {
    pub prices: Vec<DraftLookedAt>,
}

/// Publish these draft prices together, all of them or none. They count at once, for new members only.
/// It is your approval of each one that nobody has approved yet, so it is refused for one you changed yourself.
#[utoipa::path(post, path = "/v1/prices-for-new-members/publish", operation_id = "publishPricesForNewMembers", tag = "Content", request_body = PublishNewMemberPrices,
    responses((status = 200, body = NewMemberPrices), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn publish_new_member_prices(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<PublishNewMemberPrices>) -> Result<Answer> {
    caller.need_any(&["content.publish"])?;
    let mut wanted: Vec<(Uuid, i32)> = body.prices.iter().map(|p| (p.id, p.version)).collect();
    wanted.sort_unstable();
    wanted.dedup_by_key(|p| p.0);
    if wanted.is_empty() {
        return Err(Error::invalid("prices", "Choose at least one price."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/prices-for-new-members/publish").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    alone(tx).await?;
    let actor = caller.actor();
    let mut set = Vec::new();
    for (id, version) in wanted {
        reach(tx, &caller, "content.publish", id).await?;
        let known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM catalog.price_from_import WHERE item_id = $1)").bind(id).fetch_one(&mut **tx).await?;
        if !known {
            return Err(Error::invalid("prices", "One of these is not a price for new members after a move."));
        }
        let mut draft = hold(tx, id, version).await?;
        if let Some(why) = cannot_publish(&caller, &draft) {
            return Err(Error::forbidden(format!("{}: {why}", draft.title)));
        }
        if draft.status() != Status::Approved {
            answer(tx, &draft, &actor, true, None).await?;
            draft = stored(tx, id, false).await?.ok_or_else(|| Error::not_found("record"))?;
        }
        set.push(draft);
    }
    let together = Uuid::now_v7();
    go(tx, &caller, &set, None, None, Some(together)).await?;
    audit(tx, &actor, "prices.published_together", ("prices", together), None, None, Some(json!({ "part_of": together, "count": set.len() }))).await?;
    let made = view(tx, &caller, sees(&caller).as_deref()).await?;
    let answer = Answer::unversioned(StatusCode::OK, &made)?;
    change.finish(&app, answer).await
}
