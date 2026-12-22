//! Whether Harbor and the last complete import agree on who pays how much for each membership. Files change nobody's
//! bill at a club that Harbor runs, so what a later one says would otherwise be known and still not be charged.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::membership::{Life, State as On};
use harbor_core::money;
use harbor_core::shares::{Listed, OnDay, Part, Paying, Side, Sides, apart, share};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::types::Json as Held;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::turn::{Turn, turn};
use super::{MoveRow, Why, clock, decides, explain, hold, one, reasons, shares};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::settings;
use crate::change::{Answer, begin_change};
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::held_parts;

/// One payer, and what they pay for a whole period.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WhoPays {
    pub payer: String,
    pub amount_minor: i64,
}

/// A membership for which Harbor would ask others, or for another amount, than the last complete import says.
#[derive(Debug, Serialize, ToSchema)]
pub struct PayersApart {
    /// Names it when somebody says that Harbor is right. It is another one as soon as either side changes.
    pub key: String,
    pub membership_id: Uuid,
    /// The membership's number in the current system.
    pub old_id: String,
    pub plan: String,
    /// The membership's own payer in Harbor.
    pub payer: String,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    /// Everything that is not the same from the first open day on: `payer`, `price` or `currency`. `starts` when it begins on
    /// another day, `frozen_there` or `frozen_here` when only one of them has a freeze, `ended` when it has ended in the
    /// import, and `ends_here_only` when it ends in Harbor and the import still charges it. By itself: `unclear` when the
    /// import does not say clearly who pays, `unread` when it has the membership and Harbor could not read it, and
    /// `missing` when it does not have it.
    pub says: Vec<String>,
    /// The first day that is not billed yet on which the two differ. Both sides are worked out for that day.
    pub from: NaiveDate,
    /// What the import charges on that day for a whole period, whoever pays it. Nothing when it does not say.
    pub import_minor: Option<i64>,
    /// `pending`, `active`, `frozen` or `ended` on that day by the import. Nothing when it does not say.
    pub import_state: Option<String>,
    /// In what the import counts. Nothing when it does not say.
    pub import_currency: Option<String>,
    /// What Harbor charges on that day for a whole period.
    pub harbor_minor: i64,
    /// `pending`, `active`, `frozen` or `ended` on that day in Harbor.
    pub harbor_state: String,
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
    /// Whether `taken_at` is when it was made. When it is not, whoever confirms has to say it.
    pub time_known: bool,
    /// The other system said itself how new its data is.
    pub refreshed: bool,
    pub loaded_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    pub came_at: DateTime<Utc>,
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
    /// Why this list is too old to start charging by. Only for one switch, once somebody has said that all are off there.
    pub old: Option<String>,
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

    let today = settings::club(db, club).await?.today;
    let mut found: Vec<(PayersApart, Sides<Uuid>)> = Vec::new();
    let mut strangers: HashMap<Uuid, String> = HashMap::new();
    for m in &memberships {
        let next = m.billed_through.and_then(|d| d.checked_add_days(Days::new(1)));
        let begins = m.told.as_ref().map_or(m.starts_on, |t| t.first.min(m.starts_on));
        let from = next.map_or(begins, |d| d.max(begins));
        // What ended here before that is over. What is planned to end may still be charged there.
        if m.ends_on.is_some_and(|last| last < from && last < today) {
            continue;
        }
        let Some(life) = lives.remove(&m.id) else { continue };
        let ours = held.remove(&m.id).unwrap_or_default();
        let harbor_on = |day| {
            let (state, price) = (life.state_on(day), life.price_on(day));
            OnDay { state, price, charged: if state == On::Active { price } else { 0 } }
        };
        let turns = life.turns();
        let harbor = Side { own: m.own, parts: &ours, on: &harbor_on, turns: &turns };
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
            let (import_on, import_turns) = (|day| told.on(day), told.turns());
            let import = Side { own, parts: &parts, on: &import_on, turns: &import_turns };
            apart(&import, &harbor, from, told.currency == m.currency).map(|d| (d.causes.into_iter().map(|c| c.text().to_string()).collect(), d.day, d.sides))
        } else {
            let says = match (m.known, m.gone) {
                (true, _) => "unclear",
                (false, false) => "unread",
                (false, true) => "missing",
            };
            // Nobody is charged for a membership that costs nothing.
            let mut days: Vec<NaiveDate> = turns.iter().copied().filter(|d| *d > from).chain([from]).collect();
            days.sort_unstable();
            days.into_iter().find(|d| harbor_on(*d).charged != 0).map(|day| {
                let sides = share(harbor_on(day).charged, m.own, &ours, day).into_iter().map(|(who, n)| (who, 0, n)).collect();
                (vec![says.to_string()], day, sides)
            })
        };
        let Some((says, day, sides)): Option<(Vec<String>, NaiveDate, Sides<Uuid>)> = differ else { continue };
        // How it stands from the first open day on. What was billed since is no reason to ask again.
        let later = turns.iter().filter(|d| **d > from).map(|d| (Some(*d), harbor_on(*d)));
        let mut ahead: Vec<(Option<NaiveDate>, OnDay)> = std::iter::once((None, harbor_on(from))).chain(later).collect();
        ahead.dedup_by_key(|x| x.1);
        let ahead: Vec<_> = ahead.into_iter().map(|(d, on)| (d, on.state.text(), on.price)).collect();
        let told = m.told.as_ref().map(|t| Paying { billed: None, ..t.0.clone() });
        let mark = serde_json::to_vec(&(&says, told, m.own, &ours, &m.currency, ahead)).map_err(|e| Error::Broken(e.into()))?;
        let (there, here) = (m.told.as_ref().map(|t| t.0.on(day)), harbor_on(day));
        let row = PayersApart {
            key: format!("{} {}", m.id, hex::encode(&Sha256::digest(mark)[..12])),
            membership_id: m.id,
            old_id: m.old_id.clone(),
            plan: m.plan.clone(),
            payer: m.payer.clone(),
            person_id: m.person_id,
            says,
            from: day,
            import_minor: there.map(|t| t.charged),
            import_state: there.map(|t| t.state.text().into()),
            import_currency: m.told.as_ref().map(|t| t.0.currency.clone()),
            harbor_minor: here.charged,
            harbor_state: here.state.text().into(),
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
        let list = |side: &[WhoPays], currency: &str| {
            let all: Vec<String> = side.iter().map(|p| format!("{} {}", p.payer, money::format(p.amount_minor, currency))).collect();
            if all.is_empty() { "nobody".into() } else { all.join(" and ") }
        };
        let theirs = a.import_currency.as_deref().unwrap_or(&a.currency);
        let import = match (a.says.first().map(String::as_str), a.import_state.as_deref()) {
            (Some("unclear"), _) => "the import does not say clearly who pays".into(),
            (Some("unread"), _) => "Harbor could not read it in the import".into(),
            (Some("missing"), _) => "the import does not have it".into(),
            (_, Some("ended")) => "it has ended in the import".into(),
            (_, Some("pending")) => "it has not begun in the import".into(),
            (_, Some("frozen")) => "it is frozen in the import".into(),
            _ => {
                let named = if theirs == a.currency { String::new() } else { format!(" {theirs}") };
                format!("the import says {}{named}", list(&a.import, theirs))
            }
        };
        let harbor = match a.harbor_state.as_str() {
            "ended" => "it ends in Harbor".into(),
            "pending" => "it has not begun in Harbor".into(),
            "frozen" => "it is frozen in Harbor".into(),
            _ => format!("Harbor has {} {}", list(&a.harbor, &a.currency), a.currency),
        };
        format!("{} of {} ({}): {import}, and {harbor}.", a.plan, a.payer, a.old_id)
    };
    let shown: Vec<String> = open.iter().take(NAMED).map(one).collect();
    let more = if open.len() > NAMED { format!(" And {} more.", open.len() - NAMED) } else { String::new() };
    let head = if open.len() == 1 { "one membership".into() } else { format!("{} memberships", open.len()) };
    Ok(Some(format!(
        "Harbor and the last complete import do not agree on who pays how much for {head}. {}{more} Set each right in Harbor, or say why Harbor is right.",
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

/// The switch a list is about, by the number in the address.
async fn about_turn(db: &mut PgConnection, id: Uuid, at: Option<Uuid>) -> Result<Option<Turn>> {
    match at {
        Some(at) => turn(db, id, at).await.map(Some),
        None => Ok(None),
    }
}

/// The last complete import that was loaded.
async fn last_whole(db: &mut PgConnection, about: &MoveRow) -> Result<Option<ComparedImport>> {
    Ok(sqlx::query_as(
        "SELECT id, name, coalesce(taken_at, created_at) AS taken_at, taken_at IS NOT NULL AS time_known, refreshed, finished_at AS loaded_at, created_at AS came_at FROM platform.import_batch
         WHERE source = $1 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(&about.source)
    .fetch_optional(db)
    .await?)
}

/// Up to which day each of these memberships was billed there by the last complete import, and when that was loaded.
pub(super) async fn billed_there(db: &mut PgConnection, about: &MoveRow, ids: &[Uuid]) -> Result<(Option<DateTime<Utc>>, HashMap<Uuid, NaiveDate>)> {
    let loaded_at = last_whole(db, about).await?.and_then(|last| last.loaded_at);
    let through: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
        "SELECT r.target_id, (t.told ->> 'billed')::date FROM platform.payers_told t JOIN platform.import_record r ON r.source = t.source AND r.file = 'memberships' AND r.source_key = t.membership_key
         WHERE t.source = $1 AND r.target_id = ANY($2) AND t.told ->> 'billed' IS NOT NULL",
    )
    .bind(&about.source)
    .bind(ids)
    .fetch_all(db)
    .await?;
    Ok((loaded_at, through.into_iter().collect()))
}

/// Refuses a comparison with an import that was made before the old billing was said to be off. What changed there in
/// between would be on no list. `made_at` is what a person says about an export that does not say it itself.
pub(super) async fn read_after(db: &mut PgConnection, about: &MoveRow, off_at: DateTime<Utc>, made_at: Option<DateTime<Utc>>) -> Result<ComparedImport> {
    let Some(last) = last_whole(db, about).await? else {
        return Err(Error::conflict("No complete export was loaded yet, so there is nothing to compare with. Bring one."));
    };
    if let Some(why) = too_old(db, about, &last, off_at).await? {
        return Err(Error::conflict(why));
    }
    if last.time_known {
        return Ok(last);
    }
    let Some(made) = made_at else {
        return Err(Error::invalid("made_at", format!("The files of {} do not say when they were made. Say it here.", last.name)));
    };
    if made > last.came_at {
        let came = clock(db, about.club_id, last.came_at).await?;
        return Err(Error::invalid("made_at", format!("It came to Harbor on {came}, so it was made before that.")));
    }
    if made <= off_at {
        return Err(Error::conflict(stale(&clock(db, about.club_id, made).await?)));
    }
    Ok(ComparedImport { taken_at: made, ..last })
}

fn stale(made: &str) -> String {
    format!("This list is from {made}, before billing stopped there. Bring a new one.")
}

/// Why an import is too old, as far as Harbor can tell by itself. It cannot be newer than when it came.
async fn too_old(db: &mut PgConnection, about: &MoveRow, last: &ComparedImport, off_at: DateTime<Utc>) -> Result<Option<String>> {
    let made = last.taken_at.min(last.came_at);
    if made > off_at { Ok(None) } else { Ok(Some(stale(&clock(db, about.club_id, made).await?))) }
}

async fn compared(db: &mut PgConnection, about: &MoveRow, turn: Option<&Turn>) -> Result<Apart> {
    let compared_with = last_whole(db, about).await?;
    let old = match (&compared_with, turn.filter(|t| t.confirmed_at.is_none()).and_then(|t| t.off_at)) {
        (Some(last), Some(off_at)) => too_old(db, about, last, off_at).await?,
        _ => None,
    };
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
    let memberships = match turn {
        None => all(db, about, None).await?,
        // Nobody is charged for these, so there is nothing to compare.
        Some(t) if t.rehearsal || t.what == "classes" => Vec::new(),
        Some(t) => {
            let people = people(db, t).await?;
            all(db, about, people.as_deref()).await?
        }
    };
    Ok(Apart { compared_with, old, newer, memberships })
}

/// Memberships on which Harbor and the last complete import do not agree who pays or how much, to set right in Harbor or to explain.
#[utoipa::path(get, path = "/v1/moves/{id}/who-pays", operation_id = "listPayersApart", tag = "Moving data", params(("id" = Uuid, Path), ApartFind), responses((status = 200, body = Apart)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ApartFind>) -> Result<Json<Apart>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = about_turn(&mut db, id, q.turn).await?;
    Ok(Json(compared(&mut db, &about, at.as_ref()).await?))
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
pub async fn harbor_is_right(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<HarborIsRight>) -> Result<Answer> {
    caller.need("billing.write")?;
    decides(&caller)?;
    let Json(body) = body?;
    let why = Why { reason: body.reason.clone() }.text()?.to_string();
    let keys: HashSet<&str> = body.keys.iter().map(String::as_str).collect();
    if keys.is_empty() || keys.len() > TOGETHER {
        return Err(Error::invalid("keys", format!("Choose between 1 and {TOGETHER} memberships.")));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/who-pays"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, "billing.write", id).await?;
    let at = about_turn(tx, id, body.turn).await?;
    let listed = compared(tx, &about, at.as_ref()).await?.memberships;
    let these: Vec<&PayersApart> = listed.iter().filter(|a| keys.contains(a.key.as_str())).collect();
    if these.len() != keys.len() {
        return Err(Error::conflict("Something changed since this list was read. Read it again."));
    }
    if these.iter().any(|a| a.says != these[0].says) {
        return Err(Error::invalid("keys", "Choose only memberships that differ for the same cause."));
    }
    let actor = caller.actor();
    let (all, together) = (these.len(), Uuid::now_v7());
    for (n, a) in these.into_iter().enumerate() {
        let mut what = json!({ "about": "who_pays", "key": a.key, "reason": why, "membership_id": a.membership_id, "cause": a.says.join(" ") });
        if all > 1 {
            what["part_of"] = json!(together);
        }
        if all > 1 && n == 0 {
            what["count"] = json!(all);
        }
        explain(tx, id, ("who_pays", &a.key, &why), a.person_id, &actor, what).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &compared(tx, &about, at.as_ref()).await?)?;
    change.finish(&app, answer).await
}
