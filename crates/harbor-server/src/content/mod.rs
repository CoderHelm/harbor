//! Harbor's own content system: what a club sells, the rules for selling it, and what it says.
//!
//! A record is written as a draft, looked at by a second person where that is needed, and
//! published as a version that is never edited afterwards. See docs/spec/15-content.md.
//! Other parts of Harbor read what is in effect through [`crate::catalog`].

mod check;
pub mod demo;
mod differences;
mod draft;
pub(crate) mod find;
mod history;
pub(crate) mod image;
mod new_members;
pub mod one_day;
pub(crate) mod photos;
mod preview;
pub(crate) mod prices;
mod publish;
mod published;
mod read;
mod release;
mod rule_find;
mod sentence;
mod touched;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::content::{self, Kind, Names, Values};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

pub use check::*;
pub use differences::*;
pub use draft::*;
pub use find::*;
pub use history::*;
pub use image::*;
pub use new_members::*;
pub use preview::*;
pub use prices::*;
pub use publish::*;
pub use published::*;
pub use read::*;
pub use release::*;
pub use rule_find::*;

/// What somebody wrote or brought. The rules that every Harbor begins with are not among them until somebody changes them.
pub(crate) const OWN: &str = r#"SELECT 1 FROM catalog.item i WHERE (EXISTS (SELECT 1 FROM catalog.draft d WHERE d.item_id = i.id)
  OR EXISTS (SELECT 1 FROM catalog.version v WHERE v.item_id = i.id AND v.published_by <> '{"kind": "system", "name": "Harbor"}'))"#;

pub type Kinds = BTreeMap<String, Kind>;

pub async fn kinds(db: &mut PgConnection) -> Result<Vec<Kind>> {
    let rows: Vec<(Value,)> = sqlx::query_as(
        "SELECT definition || jsonb_build_object('code', code, 'needs_review', needs_review, 'ended', ended) FROM catalog.kind ORDER BY sort, code",
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(v,)| serde_json::from_value(v)).collect::<std::result::Result<_, _>>()?)
}

async fn by_code(db: &mut PgConnection) -> Result<Kinds> {
    Ok(kinds(db).await?.into_iter().map(|k| (k.code.clone(), k)).collect())
}

fn kind_of<'a>(kinds: &'a Kinds, code: &str) -> Result<&'a Kind> {
    kinds.get(code).ok_or_else(|| Error::invalid("kind", "There is no such kind of record."))
}

/// Refuses to write a kind that has a home of its own now, and says where that is.
fn still_written(kind: &str, ended: bool) -> Result<()> {
    let place = match (ended, kind) {
        (false, _) => return Ok(()),
        (_, "debt_policy") => "What happens when somebody owes is set under Billing, Setup.",
        (_, "account_map") => "Accounts and tax are set under Billing, Setup.",
        (_, "booking_policy") => "Booking rules are set under Schedule, Set up.",
        (_, "message") => "Messages are written under Members, Messages.",
        (_, "document" | "form" | "requirement") => "Papers are written under Members, Signatures.",
        _ => "Nothing in Harbor follows it.",
    };
    Err(Error::conflict(format!("This is kept to read. {place}")))
}

/// The clubs whose records the caller sees, drafts too. None is every club. A key that only reads is for
/// a website, so reading alone shows it no drafts.
fn sees(caller: &Caller) -> Option<Vec<Uuid>> {
    let any: &[&str] = match caller {
        Caller::Key { .. } => &["content.write", "content.publish"],
        _ => &["content.read", "content.write", "content.publish"],
    };
    let mut all = BTreeSet::new();
    for permission in any {
        match caller.clubs(permission) {
            Ok(None) => return None,
            Ok(Some(at)) => all.extend(at),
            Err(_) => {}
        }
    }
    Some(all.into_iter().collect())
}

/// The first question of everything that shows drafts.
fn drafts(caller: &Caller) -> Result<Option<Vec<Uuid>>> {
    if !matches!(caller, Caller::Key { .. }) {
        caller.need_any(&["content.read"])?;
    } else if caller.need_any(&["content.write"]).is_err() {
        caller.need_any(&["content.read"])?;
        return Err(Error::forbidden("This key reads what is published. Use /v1/published, or a key with the permission content.write."));
    }
    Ok(sees(caller))
}

fn overlaps(allowed: &Option<Vec<Uuid>>, clubs: &[Uuid]) -> bool {
    allowed.as_ref().is_none_or(|a| clubs.is_empty() || clubs.iter().any(|c| a.contains(c)))
}

/// Whether the caller may do this at every club a record is for.
fn covers(caller: &Caller, permission: &str, clubs: &[Uuid]) -> Result<()> {
    if clubs.is_empty() {
        return match caller.clubs(permission)? {
            None => Ok(()),
            Some(_) => Err(Error::forbidden("This is for every club, and your role covers only some of them.")),
        };
    }
    clubs.iter().try_for_each(|c| caller.need_at(permission, *c))
}

/// The clubs of a record, once for its draft, for what members see now and for each version that is still to
/// come. An empty list is every club. A record the caller does not see is as good as not there.
async fn seen(db: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<Vec<Vec<Uuid>>> {
    let bodies: Vec<Value> = sqlx::query_scalar(
        "WITH standing AS (SELECT body, number, starts_on FROM catalog.standing_version WHERE item_id = $1),
           live AS (SELECT body FROM standing WHERE starts_on IS NULL OR starts_on <= platform.today(NULL) ORDER BY starts_on DESC NULLS LAST, number DESC LIMIT 1)
         SELECT body FROM catalog.draft WHERE item_id = $1 UNION SELECT body FROM live UNION SELECT body FROM standing WHERE starts_on > platform.today(NULL)
         UNION SELECT body FROM catalog.version WHERE item_id = $1 AND NOT EXISTS (SELECT 1 FROM standing)",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    let sets: Vec<Vec<Uuid>> = bodies.iter().filter_map(Value::as_object).map(content::clubs).collect();
    let mine = sees(caller);
    if sets.iter().any(|s| overlaps(&mine, s)) { Ok(sets) } else { Err(Error::not_found("record")) }
}

/// Whether the caller may change a record: its kind is still written here, and they may do this at every club it is for now, and at every club its draft is for.
/// Otherwise somebody at one club could take a record away from another.
async fn reach(db: &mut PgConnection, caller: &Caller, permission: &str, id: Uuid) -> Result<()> {
    seen(&mut *db, caller, id).await?.iter().try_for_each(|clubs| covers(caller, permission, clubs))?;
    let (kind, ended): (String, bool) =
        sqlx::query_as("SELECT k.code, k.ended FROM catalog.item i JOIN catalog.kind k ON k.code = i.kind WHERE i.id = $1").bind(id).fetch_one(db).await?;
    still_written(&kind, ended)
}

/// A record named in what somebody writes has to be one they see.
async fn known_links(db: &mut PgConnection, caller: &Caller, kind: &Kind, values: &Values) -> Result<()> {
    if sees(caller).is_none() {
        return Ok(());
    }
    for (field, _, id) in content::links(kind, values) {
        seen(db, caller, id).await.map_err(|e| match e {
            Error::Told(_) => Error::invalid(&field, "There is no such record."),
            e => e,
        })?;
    }
    Ok(())
}

/// What the log says about a change to a record: what it is, its amount, its club when it has
/// one of its own, and `more`.
fn said(kind: &str, title: &str, values: &Values, more: Value) -> Value {
    let mut after = json!({ "kind": kind, "title": title });
    let amount = values.get("amount").unwrap_or(&Value::Null);
    if let (Some(minor), Some(currency)) = (amount["amount_minor"].as_i64(), amount["currency"].as_str()) {
        after["amount_minor"] = json!(minor);
        after["currency"] = json!(currency);
    }
    if let [club] = content::clubs(values)[..] {
        after["club_id"] = json!(club);
    }
    for (name, value) in more.as_object().into_iter().flatten().filter(|(_, v)| !v.is_null()) {
        after[name.as_str()] = value.clone();
    }
    after
}

/// The few words kept about somebody beside what they did.
fn who(actor: &Value) -> By {
    By {
        id: actor["id"].as_str().and_then(|i| i.parse().ok()),
        kind: actor["kind"].as_str().unwrap_or_default().into(),
        name: actor["name"].as_str().unwrap_or("Harbor").into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ContentBy)]
pub struct By {
    #[serde(default)]
    pub id: Option<Uuid>,
    /// `staff`, `key` or `import`.
    pub kind: String,
    #[serde(default)]
    pub name: String,
}

/// A draft as it is stored, with the last answer to a review of it.
#[derive(Clone, FromRow)]
pub(crate) struct Stored {
    item_id: Uuid,
    kind: String,
    title: String,
    #[sqlx(json)]
    body: Values,
    retires: bool,
    based_on: Option<i32>,
    restored_from: Option<i32>,
    #[sqlx(json)]
    writers: Vec<By>,
    asked: Option<Value>,
    release_id: Option<Uuid>,
    version: i32,
    updated_at: DateTime<Utc>,
    approval_id: Option<Uuid>,
    /// Of the last answer, whichever version of the draft it was about.
    answered: Option<Value>,
    /// The number of the newest version of the record.
    newest: Option<i32>,
}

const STORED: &str = "SELECT d.item_id, i.kind, d.title, d.body, d.retires, d.based_on, d.restored_from, d.writers, d.asked, d.release_id, d.version, d.updated_at,
   (SELECT a.id FROM catalog.approval a WHERE a.item_id = d.item_id AND a.draft_version = d.version AND a.approved AND a.created_at >= d.created_at
      AND NOT EXISTS (SELECT 1 FROM catalog.approval l WHERE l.item_id = a.item_id AND l.draft_version = a.draft_version AND l.created_at > a.created_at AND NOT l.approved)
    ORDER BY a.created_at DESC LIMIT 1) AS approval_id,
   (SELECT jsonb_build_object('approved', a.approved, 'note', a.note, 'by', a.by, 'at', a.created_at, 'draft_version', a.draft_version)
    FROM catalog.approval a WHERE a.item_id = d.item_id AND a.created_at >= d.created_at ORDER BY a.created_at DESC LIMIT 1) AS answered,
   (SELECT max(v.number) FROM catalog.version v WHERE v.item_id = d.item_id) AS newest
 FROM catalog.draft d JOIN catalog.item i ON i.id = d.item_id";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ContentStatus)]
pub enum Status {
    /// Being written.
    Writing,
    /// Waiting for a second person.
    Asked,
    /// Sent back with a note.
    SentBack,
    Approved,
}

impl Stored {
    fn status(&self) -> Status {
        let answer = self.answered.as_ref().filter(|a| a["draft_version"] == json!(self.version));
        match answer {
            _ if self.approval_id.is_some() => Status::Approved,
            Some(a) if a["approved"] == json!(false) => Status::SentBack,
            _ if self.asked.as_ref().is_some_and(|a| a["draft_version"] == json!(self.version)) => Status::Asked,
            _ => Status::Writing,
        }
    }
    fn clubs(&self) -> Vec<Uuid> {
        content::clubs(&self.body)
    }
    fn wrote(&self, id: Uuid) -> bool {
        self.writers.iter().any(|w| w.id == Some(id))
    }
    /// Whether something was published, by an import, since this was begun.
    fn outdated(&self) -> bool {
        self.newest != self.based_on
    }
}

async fn stored(db: &mut PgConnection, item: Uuid, lock: bool) -> Result<Option<Stored>> {
    let sql = format!("{STORED} WHERE d.item_id = $1 {}", if lock { "FOR UPDATE OF d" } else { "" });
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(item).fetch_optional(db).await?)
}

/// The draft at the version the caller read, kept from changing until the end of the transaction.
async fn hold(db: &mut PgConnection, item: Uuid, expected: i32) -> Result<Stored> {
    // Locked first and read after, so that an answer given in the meantime is seen.
    sqlx::query("SELECT 1 FROM catalog.draft WHERE item_id = $1 FOR UPDATE").bind(item).execute(&mut *db).await?;
    let Some(draft) = stored(db, item, false).await? else {
        let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM catalog.item WHERE id = $1").bind(item).fetch_optional(db).await?;
        return Err(known.map_or_else(|| Error::not_found("record"), |_| Error::conflict("There is no draft any more. It was published or thrown away.")));
    };
    if draft.version != expected {
        return Err(Error::stale());
    }
    Ok(draft)
}

/// The earliest date it is now at any of these clubs. A version starting then counts at all of them at once.
async fn today(db: &mut PgConnection, clubs: &[Uuid]) -> Result<NaiveDate> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(min(platform.local(now(), zone_moments, zone_offsets)::date), (now() AT TIME ZONE 'UTC')::date) FROM platform.club WHERE cardinality($1::uuid[]) = 0 OR id = ANY($1)",
    )
    .bind(clubs)
    .fetch_one(db)
    .await?)
}

/// What these ids are called: records by their newest name, clubs, and images by their description.
async fn names(db: &mut PgConnection, ids: &[Uuid]) -> Result<Names> {
    if ids.is_empty() {
        return Ok(Names::new());
    }
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT i.id, coalesce((SELECT title FROM catalog.standing_version v WHERE v.item_id = i.id ORDER BY number DESC LIMIT 1), d.title)
         FROM catalog.item i LEFT JOIN catalog.draft d ON d.item_id = i.id WHERE i.id = ANY($1) AND (d.item_id IS NOT NULL OR EXISTS (SELECT 1 FROM catalog.version WHERE item_id = i.id))
         UNION ALL SELECT id, name FROM platform.club WHERE id = ANY($1)
         UNION ALL SELECT id, alt FROM catalog.image WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().filter(|(_, n)| !n.is_empty()).collect())
}

/// Every id anywhere in these values.
fn ids_in(values: &Values) -> Vec<Uuid> {
    fn walk(v: &Value, out: &mut Vec<Uuid>) {
        match v {
            Value::String(s) if s.len() == 36 => out.extend(s.parse::<Uuid>().ok()),
            Value::Array(all) => all.iter().for_each(|v| walk(v, out)),
            Value::Object(o) => o.values().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    values.values().for_each(|v| walk(v, &mut out));
    out
}

/// What a record is called. One that is about another record goes by its name.
fn title(kind: &Kind, values: &Values, names: &Names) -> String {
    let said = kind.field(&kind.title_from).and_then(|f| content::say(f, values.get(&f.name), names));
    said.filter(|t| !t.is_empty()).unwrap_or_else(|| format!("{} without a name", kind.name))
}

/// The club's currencies, by club. Closed clubs are left out.
async fn open_clubs(db: &mut PgConnection) -> Result<Vec<OpenClub>> {
    Ok(sqlx::query_as("SELECT id, name, currency::text AS currency FROM platform.club WHERE state <> 'closed' ORDER BY name, id").fetch_all(db).await?)
}

#[derive(FromRow, Clone)]
struct OpenClub {
    id: Uuid,
    name: String,
    currency: String,
}

/// Marks versions whose day has come. Called after every change, by the daily run and by a clock
/// on a local server. What is answered never waits for it: a version counts from its date.
pub async fn arrive(app: &App) -> Result<usize> {
    let mut tx = app.pool.begin().await?;
    let n = publish::arrived(&mut tx).await?;
    tx.commit().await?;
    Ok(n)
}
