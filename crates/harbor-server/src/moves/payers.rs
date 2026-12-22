//! Whether Harbor and the last complete import agree on who pays for each membership. Files change nobody's bill at a
//! club that Harbor runs, so what a later one says would otherwise be known and still not be charged.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{Days, NaiveDate};
use harbor_core::money;
use harbor_core::shares::{Listed, Part, Paying, Sides, apart};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::Json as Held;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::turn::{Turn, turn};
use super::{MoveRow, one, reasons, shares};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};
use crate::imports::held_parts;

/// One payer, and what they pay for a whole period.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WhoPays {
    pub payer: String,
    pub amount_minor: i64,
}

/// A membership that Harbor would bill to others than the last complete import says.
#[derive(Debug, Serialize, ToSchema)]
pub struct PayersApart {
    /// Send this as the key of a reason about `who_pays` to say that Harbor is right. It is another one as soon as
    /// either side changes.
    pub key: String,
    pub membership_id: Uuid,
    /// The membership's number in the current system.
    pub old_id: String,
    pub plan: String,
    /// The membership's own payer in Harbor.
    pub payer: String,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    /// `other` when the import names other payers or parts, `unclear` when it does not say clearly who pays,
    /// `unread` when it has the membership and Harbor could not read it, and `missing` when it does not have it.
    pub says: String,
    /// The first day that is not billed yet on which the two differ. Both sides are worked out for that day.
    pub from: NaiveDate,
    /// What Harbor charges for a whole period, whoever pays it.
    pub whole_minor: i64,
    pub currency: String,
    /// By the import. Empty when it does not say.
    pub import: Vec<WhoPays>,
    pub harbor: Vec<WhoPays>,
    /// Why Harbor is right, once somebody has said so.
    pub reason: Option<String>,
    pub reason_by: Option<String>,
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

type Line = (NaiveDate, Option<NaiveDate>, i64);

/// A mark for somebody whom the files name and Harbor does not know.
fn stranger(l: &Listed) -> Uuid {
    let hash = Sha256::digest(format!("{} {}", l.file, l.key));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}

/// The memberships of a club, or of these people there, on which the two do not agree.
async fn all(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Vec<PayersApart>> {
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
    let mut prices: HashMap<Uuid, Vec<Line>> = HashMap::new();
    let lines: Vec<(Uuid, NaiveDate, Option<NaiveDate>, i64)> =
        sqlx::query_as("SELECT membership_id, starts_on, ends_on, amount_minor FROM memberships.membership_price_line WHERE membership_id = ANY($1)")
            .bind(&ids)
            .fetch_all(&mut *db)
            .await?;
    for (id, from, to, minor) in lines {
        prices.entry(id).or_default().push((from, to, minor));
    }
    let named: HashSet<&Listed> = memberships.iter().filter_map(|m| m.told.as_ref()).flat_map(|t| &t.0.who).collect();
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
        let ours = held.remove(&m.id).unwrap_or_default();
        let lines = prices.remove(&m.id).unwrap_or_default();
        let theirs: Option<(Uuid, Vec<Part<Uuid>>)> = m.told.as_ref().map(|t| {
            let mut who = |n: usize| {
                let l = &t.0.who[n];
                known.get(l).copied().unwrap_or_else(|| {
                    let id = stranger(l);
                    strangers.insert(id, format!("Number {}, who is not in Harbor", l.key));
                    id
                })
            };
            (who(0), t.0.parts.iter().map(|p| Part { who: who(p.who), pays: p.pays, from: p.from, to: p.to }).collect())
        });
        let says = match (&theirs, m.known, m.gone) {
            (Some(_), ..) => "other",
            (None, true, _) => "unclear",
            (None, false, false) => "unread",
            (None, false, true) => "missing",
        };
        let differ = match &theirs {
            Some((own, parts)) => apart(&lines, (*own, parts.as_slice()), (m.own, ours.as_slice()), from, m.ends_on),
            None => {
                let whole = lines.iter().filter(|l| l.0 <= from && l.1.is_none_or(|to| from <= to)).map(|l| l.2).sum();
                let sides = harbor_core::shares::share(whole, m.own, &ours, from);
                // Nobody is charged for a membership that costs nothing.
                lines.iter().any(|l| l.2 != 0).then(|| (from, sides.into_iter().map(|(who, n)| (who, 0, n)).collect()))
            }
        };
        let Some((day, sides)) = differ else { continue };
        let mark = serde_json::to_vec(&(says, &theirs, m.own, &ours)).map_err(|e| Error::Broken(e.into()))?;
        let row = PayersApart {
            key: format!("{} {}", m.id, hex::encode(&Sha256::digest(mark)[..12])),
            membership_id: m.id,
            old_id: m.old_id.clone(),
            plan: m.plan.clone(),
            payer: m.payer.clone(),
            person_id: m.person_id,
            says: says.into(),
            from: day,
            whole_minor: sides.iter().map(|s| s.2).sum(),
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
    let mut out: Vec<PayersApart> = found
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
        .collect();
    out.sort_by_key(|a| a.reason.is_some());
    Ok(out)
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
        let list = |side: &[WhoPays]| {
            let all: Vec<String> = side.iter().map(|p| format!("{} {}", p.payer, money::format(p.amount_minor, &a.currency))).collect();
            if all.is_empty() { "nobody".into() } else { all.join(" and ") }
        };
        let import = match a.says.as_str() {
            "other" => format!("the import says {}", list(&a.import)),
            "unclear" => "the import does not say clearly who pays".into(),
            "unread" => "Harbor could not read it in the import".into(),
            _ => "the import does not have it".into(),
        };
        format!("{} of {} ({}): {import}, and Harbor has {} {}.", a.plan, a.payer, a.old_id, list(&a.harbor), a.currency)
    };
    let shown: Vec<String> = open.iter().take(NAMED).map(one).collect();
    let more = if open.len() > NAMED { format!(" And {} more.", open.len() - NAMED) } else { String::new() };
    let head = if open.len() == 1 { "one membership".into() } else { format!("{} memberships", open.len()) };
    Ok(Some(format!(
        "Harbor and the last complete import do not agree on who pays for {head}. {}{more} Set each right in Harbor, or say why Harbor is right.",
        shown.join(" ")
    )))
}

/// Refuses while Harbor would bill others than the last complete import says, and nobody has said that this is right.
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

/// Memberships on which Harbor and the last complete import do not agree who pays, to set right in Harbor or to explain.
#[utoipa::path(get, path = "/v1/moves/{id}/who-pays", operation_id = "listPayersApart", tag = "Moving data", params(("id" = Uuid, Path), ApartFind), responses((status = 200, body = [PayersApart])))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ApartFind>) -> Result<Json<Vec<PayersApart>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let mut only = None;
    if let Some(at) = q.turn {
        let at = turn(&mut db, id, at).await?;
        if at.rehearsal || at.what == "classes" {
            return Ok(Json(Vec::new()));
        }
        only = people(&mut db, &at).await?;
    }
    Ok(Json(all(&mut db, &about, only.as_deref()).await?))
}
