//! What has to be right before anything goes out, looked at as if it already had.

use std::collections::{BTreeSet, HashMap};

use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDate;
use harbor_core::content::{self, FieldType, Kind};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Kinds, OpenClub, Status, Stored, by_code, drafts, kind_of, open_clubs, overlaps, reach, read::as_version, seen, sees, stored, today, touched};
use crate::app::App;
use crate::auth::Caller;
use crate::catalog::{self, Shelf, Version};
use crate::error::{Error, Problem, Result, Sent};

/// Something found by the check, on the record to open to put it right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ContentFound)]
pub struct Found {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub field: Option<String>,
    /// `needs_approval`, `not_finished`, `no_price`, `not_published`, `not_allowed`, `twice`, `changed`, `in_use` or `later`.
    pub code: String,
    pub message: String,
    /// Whether it has to be put right first. The rest is only worth knowing.
    pub stops: bool,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentChecked)]
pub struct Checked {
    /// Whether it can go out as it is.
    pub ready: bool,
    pub found: Vec<Found>,
    /// Live memberships on the plans it is about. They keep what they were sold.
    pub memberships: i64,
    /// Who a rule for freezes or leaving is for, and what stays as it was, in numbers.
    pub counted: Vec<String>,
    /// The first day it would count.
    pub starts_on: NaiveDate,
}

/// The first day a version published now would count: the one asked for, or today. What it points at may count from
/// today at a club further east, where the day is one ahead. Then it starts with that, at midnight at its own clubs.
pub(super) async fn first_day(db: &mut PgConnection, kinds: &Kinds, set: &[Stored], asked: Option<NaiveDate>) -> Result<NaiveDate> {
    // One that is for every club makes the whole set start by the earliest clock.
    let clubs: Vec<Uuid> = if set.iter().any(|d| d.clubs().is_empty()) { Vec::new() } else { set.iter().flat_map(Stored::clubs).collect() };
    let now = today(db, &clubs).await?;
    match asked {
        Some(d) if d < now => Err(Error::invalid("starts_on", "This day is over. Choose today or a later one.")),
        Some(d) if d > now + chrono::Months::new(60) => Err(Error::invalid("starts_on", "This is more than five years away.")),
        Some(d) => Ok(d),
        None => {
            let mut needed = Vec::new();
            for d in set.iter().filter(|d| !d.retires) {
                needed.extend(
                    content::links(kind_of(kinds, &d.kind)?, &d.body).into_iter().map(|(_, _, id)| id).filter(|id| !set.iter().any(|d| d.item_id == *id)),
                );
            }
            let begins: Option<NaiveDate> = sqlx::query_scalar(
                "SELECT max(first) FROM (SELECT min(coalesce(starts_on, '-infinity')) AS first FROM catalog.standing_version WHERE item_id = ANY($1) GROUP BY item_id) f
                 WHERE first > $2 AND first <= (SELECT max(platform.local(now(), zone_moments, zone_offsets)::date) FROM platform.club)",
            )
            .bind(&needed)
            .bind(now)
            .fetch_one(db)
            .await?;
            Ok(begins.unwrap_or(now))
        }
    }
}

pub(super) async fn look(db: &mut PgConnection, caller: &Caller, kinds: &Kinds, set: &[Stored], on: NaiveDate) -> Result<Vec<Found>> {
    let clubs = open_clubs(db).await?;
    let before = catalog::in_effect(db, &[], None, on).await?;
    let mut after = before.clone();
    after.retain(|v| !set.iter().any(|d| d.item_id == v.item_id));
    after.extend(set.iter().filter(|d| !d.retires).map(|d| as_version(d, on)));
    let find = |id: Uuid| after.iter().find(|v| v.item_id == id);
    let mut out = Vec::new();
    // The whole shelf is compared, and only what the caller may see is named.
    let mine = sees(caller);

    for d in set {
        let kind = kind_of(kinds, &d.kind)?;
        let refusal = match reach(&mut *db, caller, "content.publish", d.item_id).await {
            Err(Error::Told(p)) => Some(p.detail),
            other => other.map(|()| None)?,
        };
        let mut say = |code: &str, field: Option<&str>, message: String| {
            out.push(Found {
                id: d.item_id,
                kind: d.kind.clone(),
                title: d.title.clone(),
                field: field.map(Into::into),
                code: code.into(),
                message,
                stops: code != "later",
            });
        };
        if let Some(why) = refusal {
            say("not_allowed", Some("clubs"), why);
        }
        if kind.needs_review && d.status() != Status::Approved {
            let edited = d.answered.as_ref().is_some_and(|a| a["approved"] == serde_json::json!(true));
            say(
                "needs_approval",
                None,
                if edited { "This was changed after it was approved. Somebody has to look at it again." } else { "A second person has to approve this first." }
                    .into(),
            );
        }
        if d.outdated() {
            say("changed", None, "An import changed this record after the draft was begun. Look at what is there now, then save the draft again.".into());
        }
        let days = |field: &str| d.body.get(field).and_then(serde_json::Value::as_i64);
        for most in ["max_days", "days_a_year"] {
            if days("min_days").zip(days(most)).is_some_and(|(least, most)| least > most) {
                say("not_allowed", Some("min_days"), "The shortest is longer than the longest, so nobody could ever freeze.".into());
                break;
            }
        }
        if d.retires {
            for v in &after {
                // What is only kept to read holds nothing back.
                let Some(k) = kinds.get(&v.kind).filter(|k| !k.ended) else { continue };
                // A price goes quiet with its plan. A rule that names something else would be left without it.
                if content::links(k, &v.values).iter().any(|(_, to, id)| *id == d.item_id && !to.iter().any(|t| kinds.get(t).is_some_and(|t| t.sold))) {
                    let who = if overlaps(&mine, &v.clubs) { v.title.as_str() } else { "A record of another club" };
                    say("in_use", None, format!("{who} still uses this. Change that first."));
                }
            }
            if d.newest.is_none() {
                say("not_published", None, "This was never published, so there is nothing to take away.".into());
            }
            continue;
        }
        for w in content::problems(kind, &d.body) {
            say(
                "not_finished",
                Some(&w.field),
                match kind.field(&w.field) {
                    Some(f) => format!("{}: {}", f.label, w.message),
                    None => w.message,
                },
            );
        }
        for (field, to, id) in content::links(kind, &d.body) {
            match find(id) {
                Some(v) if !to.contains(&v.kind) => {
                    let what = if overlaps(&mine, &v.clubs) { v.title.as_str() } else { "This record" };
                    say("not_finished", Some(&field), format!("{what} cannot be used here."));
                }
                Some(_) => {}
                None => {
                    let what: Option<String> = match seen(&mut *db, caller, id).await {
                        Err(Error::Told(_)) => None,
                        Err(e) => return Err(e),
                        Ok(_) => sqlx::query_scalar("SELECT title FROM catalog.draft WHERE item_id = $1").bind(id).fetch_optional(&mut *db).await?,
                    };
                    let begins: Option<NaiveDate> =
                        sqlx::query_scalar("SELECT min(starts_on) FROM catalog.standing_version WHERE item_id = $1 AND starts_on > $2 AND NOT retires")
                            .bind(id)
                            .bind(on)
                            .fetch_one(&mut *db)
                            .await?;
                    let message = match (begins, what) {
                        (Some(day), _) => format!("What this points at counts from {day}. Choose that day or a later one."),
                        (None, Some(t)) => format!("{t} is not published yet. Publish it first, or put both in one release."),
                        (None, None) => "This points at something that is not there on that day.".into(),
                    };
                    say("not_published", Some(&field), message);
                }
            }
        }
        if d.clubs().iter().any(|c| !clubs.iter().any(|o| o.id == *c)) {
            say("not_finished", Some("clubs"), "One of the clubs is closed or no longer there.".into());
        }
        let pictures = content::pictures(kind, &d.body);
        if !pictures.is_empty() {
            let ids: Vec<Uuid> = pictures.iter().map(|p| p.1).collect();
            let ready: Vec<Uuid> =
                sqlx::query_scalar("SELECT id FROM catalog.image WHERE id = ANY($1) AND state = 'ready'").bind(&ids).fetch_all(&mut *db).await?;
            for (field, _) in pictures.iter().filter(|p| !ready.contains(&p.1)) {
                say("not_finished", Some(field), "This image did not arrive. Choose it again.".into());
            }
        }
        for (field, message) in currencies(kind, d, &clubs) {
            say("not_finished", Some(&field), message);
        }
        if d.kind == "plan" {
            for (field, message) in joining_fees(d, &clubs) {
                say("not_finished", Some(field), message);
            }
            let rows: Vec<Vec<Uuid>> = as_version(d, on).rows("at_clubs").map(content::clubs).collect();
            let all: Vec<Uuid> = rows.concat();
            if all.iter().collect::<BTreeSet<_>>().len() < all.len() {
                say("twice", Some("at_clubs"), "Other terms at some clubs: one of the clubs stands in two lines.".into());
            }
            if !d.clubs().is_empty() && all.iter().any(|c| !d.clubs().contains(c)) {
                say("not_finished", Some("at_clubs"), "Other terms at some clubs: the plan is not sold at one of these clubs.".into());
            }
        }
        // One they do not see can only be in the way at a club they do not cover, and that stops them already.
        for other in after.iter().filter(|v| v.item_id != d.item_id && v.kind == d.kind && overlaps(&mine, &v.clubs)) {
            if let Some((field, message)) = clash(d, other) {
                say("twice", Some(field), message);
            }
        }
        let later: Option<(NaiveDate,)> =
            sqlx::query_as("SELECT starts_on FROM catalog.standing_version WHERE item_id = $1 AND starts_on > $2 AND id NOT IN (SELECT version_id FROM catalog.not_applied) ORDER BY starts_on LIMIT 1")
                .bind(d.item_id)
                .bind(on)
                .fetch_optional(&mut *db)
                .await?;
        if let Some((day,)) = later {
            say("later", None, format!("Another version is set for {day} and takes over from this one that day."));
        }
    }

    // Everything sold that this touches: the products in it, and those whose price it changes.
    let changed: BTreeSet<Uuid> = set.iter().map(|d| d.item_id).collect();
    let sold = |v: &&Version| kinds.get(&v.kind).is_some_and(|k| k.sold && !k.ended);
    for club in clubs.iter().filter(|c| overlaps(&mine, &[c.id])) {
        let (was, will) = (Shelf::from(&before, club.id, on), Shelf::from(&after, club.id, on));
        for p in after.iter().filter(sold).filter(|p| p.clubs.is_empty() || p.clubs.contains(&club.id)) {
            let own = changed.contains(&p.item_id);
            let mut say = |code: &str, message: String| {
                out.push(Found { id: p.item_id, kind: p.kind.clone(), title: p.title.clone(), field: None, code: code.into(), message, stops: true });
            };
            // Something that already had no price is not made worse by a change to something else.
            if will.standing_price(p.item_id).is_none() && (own || was.standing_price(p.item_id).is_some()) {
                say("no_price", format!("There is no price at {}.", club.name));
            }
        }
    }
    if clubs.is_empty() {
        for d in set {
            out.push(Found {
                id: d.item_id,
                kind: d.kind.clone(),
                title: d.title.clone(),
                field: None,
                code: "not_finished".into(),
                message: "There is no club yet. Move your data in first.".into(),
                stops: true,
            });
        }
    }
    out.sort_by_key(|f| !f.stops);
    Ok(out)
}

/// Amounts have to be in the currency of every club they are for.
fn currencies(kind: &Kind, d: &Stored, clubs: &[OpenClub]) -> Vec<(String, String)> {
    let own = d.clubs();
    let theirs: BTreeSet<&str> = clubs.iter().filter(|c| own.is_empty() || own.contains(&c.id)).map(|c| c.currency.as_str()).collect();
    // The fee on joining may have another amount for each club, so [`joining_fees`] looks at that one.
    let amounts = kind.fields.iter().filter(|f| f.kind == FieldType::Money && f.name != "joining_fee" && content::shown(f, &d.body));
    amounts
        .filter_map(|f| {
            let currency = d.body.get(&f.name)?["currency"].as_str()?;
            let wrong = theirs.iter().any(|c| *c != currency);
            wrong.then(|| (f.name.clone(), format!("{}: these clubs do not all use {currency}. Make one for each currency.", f.label)))
        })
        .collect()
}

/// A club where the fee on joining is in another currency would ask for nothing, so it needs an amount of its own.
fn joining_fees(d: &Stored, clubs: &[OpenClub]) -> Vec<(&'static str, String)> {
    let own = d.clubs();
    let plan = as_version(d, NaiveDate::MAX);
    let sold = clubs.iter().filter(|c| own.is_empty() || own.contains(&c.id));
    sold.filter_map(|c| {
        let line = plan.rows("at_clubs").find(|r| content::clubs(r).contains(&c.id)).and_then(|r| r.get("joining_fee"));
        let field = if line.is_some() { "at_clubs" } else { "joining_fee" };
        let currency = line.or(d.body.get("joining_fee"))?["currency"].as_str()?;
        (currency != c.currency)
            .then(|| (field, format!("Joining fee: {} uses {}. Write its amount under Other terms at some clubs, or 0 for none.", c.name, c.currency)))
    })
    .collect()
}

/// Two records that would answer the same question with different words.
fn clash(d: &Stored, other: &Version) -> Option<(&'static str, String)> {
    let own = d.clubs();
    let meet = own.is_empty() || other.clubs.is_empty() || own.iter().any(|c| other.clubs.contains(c));
    let same = |f: &str| d.body.get(f).is_some() && d.body.get(f) == other.values.get(f);
    // Two that name different things are told apart by the more exact one. Two that are as exact as each other are not.
    let plans = |v: &content::Values| content::ids(v, "products");
    let (here, there) = (plans(&d.body), plans(&other.values));
    let same_plans = |a: &[Uuid], b: &[Uuid]| a.is_empty() == b.is_empty() && (a.is_empty() || a.iter().any(|p| b.contains(p)));
    let one_plan = same_plans(&here, &there);
    let as_exact = meet && one_plan && own.is_empty() == other.clubs.is_empty();
    let already = || format!("{} already says this for the same plans and clubs. Change that one instead.", other.title);
    match d.kind.as_str() {
        "freeze_policy" if as_exact && same("freeze_kind") => Some(("freeze_kind", already())),
        "cancel_policy" if as_exact => Some(("products", already())),
        "plan_change" if as_exact && same_plans(&content::ids(&d.body, "into"), &content::ids(&other.values, "into")) => Some(("into", already())),
        "exception_rule" if meet && own.is_empty() == other.clubs.is_empty() => Some(("clubs", already())),
        "price" if meet && same("product") && own.is_empty() == other.clubs.is_empty() => {
            let days = |v: &content::Values| {
                let day = |f: &str| v.get(f).and_then(|d| d.as_str()).and_then(|d| d.parse::<NaiveDate>().ok());
                (day("starts_on"), day("ends_on"))
            };
            let ((a, b), (c, e)) = (days(&d.body), days(&other.values));
            let dated = |x: &Option<NaiveDate>, y: &Option<NaiveDate>| x.is_some() || y.is_some();
            let apart = b.zip(c).is_some_and(|(b, c)| b < c) || e.zip(a).is_some_and(|(e, a)| e < a);
            (dated(&a, &b) == dated(&c, &e) && !apart)
                .then(|| ("amount", format!("{} already has a price for the same club and days. Change that one instead.", other.title)))
        }
        "club_details" if meet => Some(("clubs", format!("{} already describes this club. Change that one instead.", other.title))),
        _ => None,
    }
}

pub(super) async fn held(db: &mut PgConnection, caller: &Caller, set: &[Stored]) -> Result<i64> {
    // A rule says for itself who it is for.
    let sold = || set.iter().filter(|d| !touched::RULES.contains(&d.kind.as_str()));
    let mut plans: Vec<Uuid> = sold().map(|d| d.item_id).collect();
    plans.extend(sold().flat_map(|d| content::ids(&d.body, "product").into_iter().chain(content::ids(&d.body, "products"))));
    Ok(sqlx::query_scalar("SELECT count(*) FROM memberships.membership WHERE plan_id = ANY($1) AND state IN ('active', 'frozen', 'pending') AND ($2::uuid[] IS NULL OR club_id = ANY($2))")
        .bind(plans)
        .bind(sees(caller))
        .fetch_one(db)
        .await?)
}

/// Stops with the first thing to put right, and says how many more there are.
pub(super) fn pass(found: &[Found]) -> Result<()> {
    let stops: Vec<&Found> = found.iter().filter(|f| f.stops).collect();
    let Some(first) = stops.first() else { return Ok(()) };
    let more = match stops.len() {
        1 => String::new(),
        2 => " One more thing has to be put right.".into(),
        n => format!(" {} more things have to be put right.", n - 1),
    };
    Err(Error::conflict(format!("{}: {}{more}", first.title, first.message)))
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentGoing)]
pub struct Going {
    /// The first day it counts, in each club's own time zone. Missing is now.
    pub starts_on: Option<NaiveDate>,
}

/// What publishing this draft would run into. Changes nothing.
#[utoipa::path(post, path = "/v1/content/{id}/check", operation_id = "checkContent", tag = "Content", params(("id" = Uuid, Path)), request_body = Going,
    responses((status = 200, body = Checked), (status = 404, body = Problem)))]
pub async fn check_item(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<Going>) -> Result<Json<Checked>> {
    drafts(&caller)?;
    let Json(body) = body?;
    let mut db = app.pool.acquire().await?;
    seen(&mut db, &caller, id).await?;
    let draft = stored(&mut db, id, false).await?.ok_or_else(|| Error::not_found("draft"))?;
    Ok(Json(checked(&mut db, &caller, &[draft], body.starts_on).await?))
}

pub(super) async fn checked(db: &mut PgConnection, caller: &Caller, set: &[Stored], asked: Option<NaiveDate>) -> Result<Checked> {
    let kinds = by_code(db).await?;
    let starts_on = first_day(db, &kinds, set, asked).await?;
    let found = look(db, caller, &kinds, set, starts_on).await?;
    Ok(Checked {
        ready: !set.is_empty() && !found.iter().any(|f| f.stops),
        memberships: held(db, caller, set).await?,
        counted: touched::said(db, caller, set, starts_on).await?,
        found,
        starts_on,
    })
}

/// How many times each record is in the list, for the pages that show a sum.
pub(super) fn per_item(found: &[Found]) -> HashMap<Uuid, usize> {
    found.iter().filter(|f| f.stops).fold(HashMap::new(), |mut m, f| {
        *m.entry(f.id).or_default() += 1;
        m
    })
}
