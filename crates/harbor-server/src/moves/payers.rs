//! Whether Harbor and the last complete import agree on who pays how much for each membership. Files change nobody's
//! bill at a club that Harbor runs, so what a later one says would otherwise be known and still not be charged.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::membership::Life;
use harbor_core::money;
use harbor_core::shares::{Listed, Part, Paying, Side, Sides, Unsettled, apart, both};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::types::Json as Held;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::turn::{Turn, turn};
use super::{MoveRow, Why, decides, explain, hold, one, reasons, shares};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, begin_change};
use crate::error::{Error, Problem, Result};
use crate::imports::held_parts;

/// One payer, and what they pay for a whole period.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WhoPays {
    pub payer: String,
    pub amount_minor: i64,
}

/// A membership for which Harbor would ask others, or for another amount, than the last complete import says, or nobody.
#[derive(Debug, Serialize, ToSchema)]
pub struct PayersApart {
    /// Names it when somebody says that Harbor is right. It is another one as soon as either side changes.
    pub key: String,
    /// Nothing when it is not in Harbor.
    pub membership_id: Option<Uuid>,
    /// The membership's number in the current system.
    pub old_id: String,
    pub plan: String,
    /// The membership's own payer in Harbor. Everybody the import names when it is not in Harbor.
    pub payer: String,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    /// What is not the same: `payer`, `price`, `payer_and_price` or `currency`. `ended` when it costs nothing any more by
    /// the import, `unclear` when that does not say clearly who pays, `unread` when it has the membership and Harbor
    /// could not read it, and `missing` when it does not have it. `nobody` when Harbor did not load it, because the import
    /// does not say clearly who pays, so that nobody would be billed.
    pub says: String,
    /// The first day that is not billed yet on which the two differ. Both sides are worked out for that day.
    pub from: NaiveDate,
    /// What a whole period costs by the import, whoever pays it. Nothing when it does not say.
    pub import_minor: Option<i64>,
    /// In what the import counts. Nothing when it does not say.
    pub import_currency: Option<String>,
    /// What a whole period costs in Harbor.
    pub harbor_minor: i64,
    pub currency: String,
    /// By the import, from its own price. Empty when it does not say.
    pub import: Vec<WhoPays>,
    /// By Harbor, from its own price.
    pub harbor: Vec<WhoPays>,
    /// Why Harbor is right, once somebody has said so.
    pub reason: Option<String>,
    pub reason_by: Option<String>,
}

/// The import that Harbor was held against.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct ComparedImport {
    pub id: Uuid,
    pub name: String,
    /// When the export was made, or when it came where that is not known.
    pub taken_at: DateTime<Utc>,
    pub loaded_at: Option<DateTime<Utc>>,
}

/// An import that came later and was not compared.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct NewerImport {
    pub id: Uuid,
    pub name: String,
    pub taken_at: DateTime<Utc>,
    /// `not_loaded` when it is complete and was only checked, `changes` when it holds only what changed.
    pub why: String,
}

/// Where Harbor and the last complete import do not agree.
#[derive(Debug, Serialize, ToSchema)]
pub struct Apart {
    /// Nothing as long as no complete import was loaded.
    pub compared_with: Option<ComparedImport>,
    /// The newest of each kind.
    pub newer: Vec<NewerImport>,
    pub memberships: Vec<PayersApart>,
}

#[derive(FromRow)]
struct Membership {
    id: Uuid,
    old_id: String,
    gone: bool,
    known: bool,
    told: Option<Held<Paying>>,
    own: Uuid,
    payer: String,
    person_id: Option<Uuid>,
    currency: String,
    plan: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    billed_through: Option<NaiveDate>,
}

/// A mark for somebody whom the files name and Harbor does not know.
fn stranger(l: &Listed) -> Uuid {
    let hash = Sha256::digest(format!("{} {}", l.file, l.key));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}

/// The first of these days, or `from` itself, on which this holds.
fn costs(days: impl Iterator<Item = NaiveDate>, from: NaiveDate, until: Option<NaiveDate>, holds: &dyn Fn(NaiveDate) -> bool) -> Option<NaiveDate> {
    let mut days: Vec<NaiveDate> = days.filter(|d| *d > from && until.is_none_or(|u| *d <= u)).chain([from]).collect();
    days.sort_unstable();
    days.into_iter().find(|d| holds(*d))
}

/// Memberships of a club, or that concern these people, that the last complete import left out because it does not say
/// clearly who pays. They are in no list of Harbor's own, so nobody would miss their bills.
async fn left_out(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Vec<PayersApart>> {
    let (Some(club), Some(source)) = (about.club_id, about.source.as_deref()) else { return Ok(Vec::new()) };
    let rows: Vec<(Held<Unsettled>, String, Vec<String>, Vec<Uuid>)> = sqlx::query_as(
        "WITH last AS (SELECT shares FROM platform.import_batch WHERE source = $2 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1),
           here AS (SELECT file, source_key, target_id FROM platform.import_record WHERE source = $2)
         SELECT u.it, coalesce(pl.name, 'Plan ' || (u.it ->> 'plan')),
           ARRAY(SELECT coalesce(p.first_name || ' ' || p.last_name, co.name, 'Number ' || (w.who ->> 'key')) FROM jsonb_array_elements(u.it -> 'payers') WITH ORDINALITY w(who, at)
             LEFT JOIN here h ON h.file = w.who ->> 'file' AND h.source_key = w.who ->> 'key'
             LEFT JOIN people.person p ON p.id = h.target_id LEFT JOIN people.company co ON co.id = h.target_id ORDER BY w.at),
           ARRAY(SELECT h.target_id FROM here h WHERE h.file = 'people' AND (h.source_key IN (SELECT jsonb_array_elements_text(u.it -> 'covers'))
             OR h.source_key IN (SELECT w ->> 'key' FROM jsonb_array_elements(u.it -> 'payers') w WHERE w ->> 'file' = 'people')))
         FROM last CROSS JOIN LATERAL jsonb_array_elements(last.shares -> 'unsettled') WITH ORDINALITY u(it, at)
         LEFT JOIN here c ON c.file = 'clubs' AND c.source_key = u.it ->> 'club'
         LEFT JOIN here l ON l.file = 'plans' AND l.source_key = u.it ->> 'plan' LEFT JOIN catalog.plan pl ON pl.id = l.target_id
         -- One whose club did not come in could be of any club.
         WHERE (c.target_id = $1 OR c.target_id IS NULL) AND NOT EXISTS (SELECT 1 FROM here m WHERE m.file = 'memberships' AND m.source_key = u.it ->> 'id')
         ORDER BY u.at",
    )
    .bind(club)
    .bind(source)
    .fetch_all(db)
    .await?;
    let mut out = Vec::new();
    for (Held(u), plan, payers, concerns) in rows {
        let Some(from) = u.from else { continue };
        if people.is_some_and(|p| !concerns.iter().any(|c| p.contains(c))) {
            continue;
        }
        let mark = serde_json::to_vec(&u).map_err(|e| Error::Broken(e.into()))?;
        out.push(PayersApart {
            key: format!("{} {}", u.id, hex::encode(&Sha256::digest(mark)[..12])),
            membership_id: None,
            old_id: u.id,
            plan,
            payer: payers.join(" or "),
            person_id: None,
            says: "nobody".into(),
            from,
            import_minor: Some(u.amount_minor),
            import_currency: Some(u.currency.clone()),
            harbor_minor: 0,
            currency: u.currency,
            import: Vec::new(),
            harbor: Vec::new(),
            reason: None,
            reason_by: None,
        });
    }
    Ok(out)
}

/// The memberships of a club, or of these people there, on which the two do not agree, and those that nobody would bill.
async fn all(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Vec<PayersApart>> {
    let mut out = left_out(db, about, people).await?;
    if !out.is_empty() {
        let mut said = reasons(db, about, "who_pays").await?;
        for a in &mut out {
            (a.reason, a.reason_by) = said.remove(&a.key).unzip();
        }
    }
    out.append(&mut in_harbor(db, about, people).await?);
    out.sort_by_key(|a| a.reason.is_some());
    Ok(out)
}

/// The memberships in Harbor on which the two do not agree.
async fn in_harbor(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Vec<PayersApart>> {
    let (Some(club), Some(source)) = (about.club_id, about.source.as_deref()) else { return Ok(Vec::new()) };
    let memberships: Vec<Membership> = sqlx::query_as(
        "SELECT m.id, r.source_key AS old_id, r.gone_at IS NOT NULL AS gone, t.membership_key IS NOT NULL AS known, t.told, coalesce(a.person_id, a.company_id, a.id) AS own,
           coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name') AS payer, a.person_id, a.currency::text AS currency, c.name AS plan, m.starts_on, m.ends_on,
           greatest(m.billed_through, (SELECT max(d.last_day) FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL)) AS billed_through
         FROM memberships.membership m JOIN platform.import_record r ON r.source = $2 AND r.file = 'memberships' AND r.target_id = m.id
         JOIN billing.account a ON a.id = m.account_id JOIN catalog.plan c ON c.id = m.plan_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
         LEFT JOIN platform.payers_told t ON t.source = r.source AND t.membership_key = r.source_key
         WHERE m.club_id = $1 AND m.state <> 'ended' AND c.billing_cadence <> 'once'
           AND CASE WHEN $3::uuid[] IS NOT NULL THEN a.person_id = ANY($3)
             ELSE NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = $1 AND h.ended_at IS NULL) END
         ORDER BY lower(coalesce(p.last_name || ' ' || p.first_name, co.name)), m.id",
    )
    .bind(club)
    .bind(source)
    .bind(people)
    .fetch_all(&mut *db)
    .await?;
    if memberships.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = memberships.iter().map(|m| m.id).collect();
    let mut held = held_parts(db, &ids).await?;
    let mut lives: HashMap<Uuid, Life> = crate::memberships::known(db, &ids).await?.into_iter().map(|k| (k.membership_id, k.life)).collect();
    let told = memberships.iter().filter_map(|m| m.told.as_ref());
    let named: HashSet<&Listed> = told.flat_map(|t| t.0.parts.iter().map(|p| &p.who).chain([&t.0.own])).collect();
    let (files, keys): (Vec<&str>, Vec<&str>) = named.iter().map(|l| (l.file.as_str(), l.key.as_str())).unzip();
    let known: Vec<(String, String, Uuid)> = sqlx::query_as(
        "SELECT r.file, r.source_key, r.target_id FROM unnest($2::text[], $3::text[]) k(file, key) JOIN platform.import_record r ON r.source = $1 AND r.file = k.file AND r.source_key = k.key",
    )
    .bind(source)
    .bind(&files)
    .bind(&keys)
    .fetch_all(&mut *db)
    .await?;
    let known: HashMap<Listed, Uuid> = known.into_iter().map(|(file, key, id)| (Listed { file, key }, id)).collect();

    let mut found: Vec<(PayersApart, Sides<Uuid>)> = Vec::new();
    let mut strangers: HashMap<Uuid, String> = HashMap::new();
    for m in &memberships {
        let next = m.billed_through.and_then(|d| d.checked_add_days(Days::new(1)));
        let from = next.map_or(m.starts_on, |d| d.max(m.starts_on));
        if m.ends_on.is_some_and(|last| last < from) {
            continue;
        }
        let Some(life) = lives.remove(&m.id) else { continue };
        let ours = held.remove(&m.id).unwrap_or_default();
        let (harbor_price, turns) = (|day| life.price_on(day), life.turns());
        let harbor = Side { own: m.own, parts: &ours, price: &harbor_price, turns: &turns };
        let differ = if let Some(Held(told)) = &m.told {
            let mut who = |l: &Listed| {
                known.get(l).copied().unwrap_or_else(|| {
                    let id = stranger(l);
                    strangers.insert(id, format!("Number {}, who is not in Harbor", l.key));
                    id
                })
            };
            let own = who(&told.own);
            let parts: Vec<Part<Uuid>> = told.parts.iter().map(|p| Part { who: who(&p.who), pays: p.pays, from: p.from, to: p.to }).collect();
            let (import_price, import_turns) = (|day| told.price_on(day), told.turns());
            let import = Side { own, parts: &parts, price: &import_price, turns: &import_turns };
            if told.currency == m.currency {
                apart(&import, &harbor, from, m.ends_on).map(|(day, sides)| {
                    let price_differs = import_price(day) != harbor_price(day);
                    let payers_differ = apart(&Side { price: &harbor_price, turns: &turns, ..import }, &harbor, from, m.ends_on).is_some();
                    let says = match (payers_differ, price_differs) {
                        _ if told.last.is_some_and(|last| last < day) => "ended",
                        (true, true) => "payer_and_price",
                        (true, false) => "payer",
                        _ => "price",
                    };
                    (says, day, sides)
                })
            } else {
                let days = turns.iter().chain(&import_turns).copied();
                costs(days, from, m.ends_on, &|day| harbor_price(day) != 0 || import_price(day) != 0).map(|day| ("currency", day, both(&import, &harbor, day)))
            }
        } else {
            let says = match (m.known, m.gone) {
                (true, _) => "unclear",
                (false, false) => "unread",
                (false, true) => "missing",
            };
            // Nobody is charged for a membership that costs nothing.
            costs(turns.iter().copied(), from, m.ends_on, &|day| harbor_price(day) != 0)
                .map(|day| (says, day, harbor_core::shares::share(harbor_price(day), m.own, &ours, day).into_iter().map(|(who, n)| (who, 0, n)).collect()))
        };
        let Some((says, day, sides)) = differ else { continue };
        let mut segments: Vec<(NaiveDate, i64)> = turns.iter().map(|d| (*d, harbor_price(*d))).collect();
        segments.dedup_by_key(|c| c.1);
        let mark =
            serde_json::to_vec(&(says, m.told.as_ref().map(|t| &t.0), m.own, &ours, &m.currency, m.ends_on, segments)).map_err(|e| Error::Broken(e.into()))?;
        let row = PayersApart {
            key: format!("{} {}", m.id, hex::encode(&Sha256::digest(mark)[..12])),
            membership_id: Some(m.id),
            old_id: m.old_id.clone(),
            plan: m.plan.clone(),
            payer: m.payer.clone(),
            person_id: m.person_id,
            says: says.into(),
            from: day,
            import_minor: m.told.as_ref().map(|t| t.0.price_on(day)),
            import_currency: m.told.as_ref().map(|t| t.0.currency.clone()),
            harbor_minor: harbor_price(day),
            currency: m.currency.clone(),
            import: Vec::new(),
            harbor: Vec::new(),
            reason: None,
            reason_by: None,
        };
        found.push((row, sides));
    }
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let who: Vec<Uuid> = found.iter().flat_map(|f| &f.1).map(|s| s.0).collect();
    let mut names: HashMap<Uuid, String> = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1) UNION ALL SELECT id, name FROM people.company WHERE id = ANY($1)",
    )
    .bind(who)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    names.extend(strangers);
    let mut said = reasons(db, about, "who_pays").await?;
    let side = |all: &mut dyn Iterator<Item = (Uuid, i64)>| {
        let name = |id| names.get(&id).cloned().unwrap_or("A payer without a name".into());
        let mut out: Vec<WhoPays> = all.filter(|s| s.1 != 0).map(|(who, amount_minor)| WhoPays { payer: name(who), amount_minor }).collect();
        out.sort_by_key(|p| p.payer.to_lowercase());
        out
    };
    Ok(found
        .into_iter()
        .map(|(row, sides)| {
            let reason = said.remove(&row.key);
            PayersApart {
                import: side(&mut sides.iter().map(|s| (s.0, s.1))),
                harbor: side(&mut sides.iter().map(|s| (s.0, s.2))),
                reason_by: reason.as_ref().map(|r| r.1.clone()),
                reason: reason.map(|r| r.0),
                ..row
            }
        })
        .collect())
}

/// How many memberships a refusal names with both sides.
const NAMED: usize = 3;

/// What stands in the way as long as nobody has settled where the two differ. Nothing when they agree.
pub(super) async fn apart_now(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Option<String>> {
    let open: Vec<PayersApart> = all(db, about, people).await?.into_iter().filter(|a| a.reason.is_none()).collect();
    if open.is_empty() {
        return Ok(None);
    }
    let one = |a: &PayersApart| {
        if a.says == "nobody" {
            let price = money::format(a.import_minor.unwrap_or_default(), &a.currency);
            return format!(
                "{} of {} ({}): the import does not say clearly who pays, so it is not in Harbor and nobody would be billed the {price} {}.",
                a.plan, a.payer, a.old_id, a.currency
            );
        }
        let list = |side: &[WhoPays], currency: &str| {
            let all: Vec<String> = side.iter().map(|p| format!("{} {}", p.payer, money::format(p.amount_minor, currency))).collect();
            if all.is_empty() { "nobody".into() } else { all.join(" and ") }
        };
        let import = match a.says.as_str() {
            "ended" => "it has ended in the import".into(),
            "unclear" => "the import does not say clearly who pays".into(),
            "unread" => "Harbor could not read it in the import".into(),
            "missing" => "the import does not have it".into(),
            _ => {
                let theirs = a.import_currency.as_deref().unwrap_or(&a.currency);
                let named = if theirs == a.currency { String::new() } else { format!(" {theirs}") };
                format!("the import says {}{named}", list(&a.import, theirs))
            }
        };
        format!("{} of {} ({}): {import}, and Harbor has {} {}.", a.plan, a.payer, a.old_id, list(&a.harbor, &a.currency), a.currency)
    };
    let shown: Vec<String> = open.iter().take(NAMED).map(one).collect();
    let more = if open.len() > NAMED { format!(" And {} more.", open.len() - NAMED) } else { String::new() };
    let head = if open.len() == 1 { "one membership".into() } else { format!("{} memberships", open.len()) };
    Ok(Some(format!(
        "Harbor and the last complete import do not agree on who pays how much for {head}. {}{more} Set each right in Harbor or in the files, or say why Harbor is right.",
        shown.join(" ")
    )))
}

/// Refuses while Harbor would bill others, or another amount, than the last complete import says, and nobody has said that this is right.
pub(super) async fn agree(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<()> {
    apart_now(db, about, people).await?.map_or(Ok(()), |why| Err(Error::conflict(why)))
}

/// Refuses a switch as long as something is open about who pays, for a club or for these people there.
pub(super) async fn settled(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<()> {
    shares::settled(db, about).await?;
    agree(db, about, people).await
}

/// The people a turn is about. Nothing when it is about the whole club.
pub(super) async fn people(db: &mut PgConnection, turn: &Turn) -> Result<Option<Vec<Uuid>>> {
    if turn.what != "people" {
        return Ok(None);
    }
    Ok(Some(sqlx::query_scalar("SELECT person_id FROM platform.person_here WHERE turn_id = $1").bind(turn.id).fetch_all(db).await?))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ApartFind {
    /// Only what this switch is about. Without it, the whole club.
    pub turn: Option<Uuid>,
}

/// The people a switch is about, by the number in the address. Nothing is compared for a rehearsal or for classes.
async fn about_whom(db: &mut PgConnection, id: Uuid, at: Option<Uuid>) -> Result<Option<Option<Vec<Uuid>>>> {
    let Some(at) = at else { return Ok(Some(None)) };
    let at = turn(db, id, at).await?;
    if at.rehearsal || at.what == "classes" { Ok(None) } else { people(db, &at).await.map(Some) }
}

async fn compared(db: &mut PgConnection, about: &MoveRow, whom: Option<Option<Vec<Uuid>>>) -> Result<Apart> {
    let compared_with: Option<ComparedImport> = sqlx::query_as(
        "SELECT id, name, coalesce(taken_at, created_at) AS taken_at, finished_at AS loaded_at FROM platform.import_batch
         WHERE source = $1 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(&about.source)
    .fetch_optional(&mut *db)
    .await?;
    let newer: Vec<NewerImport> = sqlx::query_as(
        "SELECT DISTINCT ON (x.why) x.id, x.name, x.taken_at, x.why FROM (
           SELECT id, name, coalesce(taken_at, created_at) AS taken_at, created_at, CASE WHEN whole THEN 'not_loaded' ELSE 'changes' END AS why FROM platform.import_batch
           WHERE source = $1 AND state <> 'receiving' AND NOT (whole AND state = 'done') AND created_at > coalesce((SELECT created_at FROM platform.import_batch WHERE id = $2), '-infinity')) x
         ORDER BY x.why, x.created_at DESC, x.id DESC",
    )
    .bind(&about.source)
    .bind(compared_with.as_ref().map(|c| c.id))
    .fetch_all(&mut *db)
    .await?;
    let memberships = match whom {
        Some(people) => all(db, about, people.as_deref()).await?,
        None => Vec::new(),
    };
    Ok(Apart { compared_with, newer, memberships })
}

/// Memberships on which Harbor and the last complete import do not agree who pays or how much, to set right in Harbor or to explain.
#[utoipa::path(get, path = "/v1/moves/{id}/who-pays", operation_id = "listPayersApart", tag = "Moving data", params(("id" = Uuid, Path), ApartFind), responses((status = 200, body = Apart)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ApartFind>) -> Result<Json<Apart>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let whom = about_whom(&mut db, id, q.turn).await?;
    Ok(Json(compared(&mut db, &about, whom).await?))
}

/// The most that can be answered at once.
const TOGETHER: usize = 1_000;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct HarborIsRight {
    /// The `key` of each membership. Several have to differ for the same cause.
    pub keys: Vec<String>,
    pub reason: String,
    /// The switch whose list they are on, as in the question. Without it, the whole club.
    pub turn: Option<Uuid>,
}

/// Say for these memberships that Harbor is right and the import is not. Each is kept by itself, with your name and the reason. A key cannot say it.
#[utoipa::path(post, path = "/v1/moves/{id}/who-pays", operation_id = "sayHarborIsRight", tag = "Moving data", params(("id" = Uuid, Path)), request_body = HarborIsRight, responses((status = 200, body = Apart), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn harbor_is_right(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<HarborIsRight>,
) -> Result<Answer> {
    caller.need("billing.write")?;
    decides(&caller)?;
    let why = Why { reason: body.reason.clone() }.text()?.to_string();
    let keys: HashSet<&str> = body.keys.iter().map(String::as_str).collect();
    if keys.is_empty() || keys.len() > TOGETHER {
        return Err(Error::invalid("keys", format!("Choose between 1 and {TOGETHER} memberships.")));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/who-pays"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, "billing.write", id).await?;
    let whom = about_whom(tx, id, body.turn).await?;
    let listed = compared(tx, &about, whom.clone()).await?.memberships;
    let these: Vec<&PayersApart> = listed.iter().filter(|a| keys.contains(a.key.as_str())).collect();
    if these.len() != keys.len() {
        return Err(Error::conflict("Something changed since this list was read. Read it again."));
    }
    if these.iter().any(|a| a.says != these[0].says) {
        return Err(Error::invalid("keys", "Choose only memberships that differ for the same cause."));
    }
    let actor = caller.actor();
    for a in these {
        let what = json!({ "about": "who_pays", "key": a.key, "reason": why, "membership_id": a.membership_id, "cause": a.says });
        explain(tx, id, ("who_pays", &a.key, &why), a.person_id, &actor, what).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &compared(tx, &about, whom).await?)?;
    change.finish(&app, answer).await
}
