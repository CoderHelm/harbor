//! Whether Harbor and the last complete import agree on who pays how much for each membership. Files change nobody's
//! bill at a club that Harbor runs, so what a later one says would otherwise be known and still not be charged.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::membership::{Life, State as On};
use harbor_core::money;
use harbor_core::shares::{Listed, OnDay, Part, Paying, Side, Sides, Unbilled, apart, share};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::types::Json as Held;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::turn::{Turn, turn};
use super::{MoveRow, Why, balances, clock, explain, one_there, reasons, shares};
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

/// A row of a file as it was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SentRow {
    pub file: String,
    pub line: u64,
}

/// A sum in one currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SkippedSum {
    pub amount_minor: i64,
    pub currency: String,
}

/// Rows of the last complete import that were left out because of a word somebody said to leave out, at all clubs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SkippedRows {
    /// What the column is, such as `membership status`.
    pub what: String,
    /// Their word in it.
    pub value: String,
    pub rows: i64,
    /// How many of them have a price.
    pub priced: i64,
    /// Those prices together.
    pub sums: Vec<SkippedSum>,
}

impl SkippedRows {
    pub(super) fn in_words(&self) -> String {
        let rows = if self.rows == 1 { "1 row was".into() } else { format!("{} rows were", self.rows) };
        let all: Vec<String> = self.sums.iter().map(|s| format!("{} {}", money::format(s.amount_minor, &s.currency), s.currency)).collect();
        let paid = match self.priced {
            0 => String::new(),
            1 => format!(", and 1 of them has a price, {}", all.join(" and ")),
            n => format!(", and {n} of them have a price, {} together", all.join(" and ")),
        };
        format!("{rows} left out because {} is \"{}\"{paid}.", self.what, self.value)
    }
}

/// What the last complete import left out by a word.
pub(super) async fn skipped(db: &mut PgConnection, source: Option<&str>) -> Result<Vec<SkippedRows>> {
    let all: Option<Option<Held<Vec<SkippedRows>>>> = sqlx::query_scalar(
        "SELECT shares -> 'skipped' FROM platform.import_batch WHERE source = $1 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(source)
    .fetch_optional(db)
    .await?;
    Ok(all.flatten().map(|a| a.0).unwrap_or_default())
}

/// Refuses a switch when changes came in after the last complete import. A paid membership that was refused among them is on no list.
/// Some members first wait only for changes with such a one, because the regular updates go on for everybody else.
pub(super) async fn changes_since(db: &mut PgConnection, source: Option<&str>, club: bool) -> Result<Option<String>> {
    let since: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.import_batch c WHERE c.source = $1 AND c.state = 'done' AND NOT c.whole
           AND coalesce(c.taken_at, c.created_at) > (SELECT coalesce(w.taken_at, w.created_at) FROM platform.import_batch w
             WHERE w.source = $1 AND w.state = 'done' AND w.whole ORDER BY w.finished_at DESC, w.id DESC LIMIT 1)
           AND ($2 OR c.shares -> 'unbilled' <> '[]' OR EXISTS (SELECT 1 FROM platform.import_problem p WHERE p.batch_id = c.id AND p.severity = 'refused' AND p.file = 'memberships')))",
    )
    .bind(source)
    .bind(club)
    .fetch_one(db)
    .await?;
    Ok(since.then(|| {
        "Changes came in after the last complete import, so Harbor cannot tell whether every paid membership is in. Send a complete export and load it.".into()
    }))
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
    /// The club its rows name, when that is another one. It stands here because its payer pays here too. A reason counts for
    /// this club, and the other one is asked by itself.
    pub other_club: Option<String>,
    pub plan: String,
    /// The membership's own payer in Harbor. Everybody the import names when it is not in Harbor.
    pub payer: String,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    /// Everything that is not the same from the first open day on: `payer`, `price` or `currency`. `starts` when it begins on
    /// another day, `frozen_there` or `frozen_here` when only one of them has a freeze, `ended` when it has ended in the
    /// import, and `ends_here_only` when it ends in Harbor and the import still charges it. By itself: `unclear` when the
    /// import does not say clearly who pays, `unread` when it has the membership and Harbor could not read it, `missing`
    /// when it does not have it, and `nobody` when its rows were refused and Harbor does not have it, so that nobody would
    /// be billed.
    pub says: Vec<String>,
    /// The first day that is not billed yet on which the two differ. Both sides are worked out for that day. Nothing when it
    /// was refused and does not say.
    pub from: Option<NaiveDate>,
    /// What the import charges on that day for a whole period, whoever pays it. Nothing when it does not say.
    pub import_minor: Option<i64>,
    /// `pending`, `active`, `frozen` or `ended` on that day by the import. Nothing when it does not say.
    pub import_state: Option<String>,
    /// In what the import counts. Nothing when it does not say.
    pub import_currency: Option<String>,
    /// What Harbor charges on that day for a whole period.
    pub harbor_minor: i64,
    /// `pending`, `active`, `frozen` or `ended` on that day in Harbor, and `missing` when Harbor does not have it.
    pub harbor_state: String,
    pub currency: String,
    /// By the import, from its own price. Empty when it does not say.
    pub import: Vec<WhoPays>,
    /// By Harbor, from its own price.
    pub harbor: Vec<WhoPays>,
    /// What several refused ones have in common. Nothing when it was not refused.
    pub cause: Option<String>,
    /// Why this one was refused.
    pub why: Option<String>,
    /// Its rows that were refused.
    pub rows: Vec<SentRow>,
    /// Every price those rows name. Empty when none can be read.
    pub prices: Vec<i64>,
    /// Why Harbor is right, once somebody has said so.
    pub reason: Option<String>,
    pub reason_by: Option<String>,
}

/// Stands in `says` for a paid membership that Harbor does not have.
const NOBODY: &str = "nobody";

impl PayersApart {
    pub(super) fn nobody_pays(&self) -> bool {
        self.says.first().is_some_and(|s| s == NOBODY)
    }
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
    /// Counted over all clubs, so it is empty for whoever sees the billing of some only.
    pub skipped: Vec<SkippedRows>,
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

/// A paid membership that an import could not bring, as it is kept with the import.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LeftOut {
    #[serde(flatten)]
    pub it: Unbilled,
    pub why: String,
    pub rows: Vec<SentRow>,
}

#[derive(FromRow)]
struct LeftOutRow {
    it: Held<LeftOut>,
    other_club: Option<String>,
    plan: String,
    payers: Vec<String>,
    covers: Vec<String>,
    concerns: Vec<Uuid>,
}

/// Those of these memberships that Harbor has and that cost something, as an earlier import left them.
pub(crate) async fn still_billed(db: &mut PgConnection, source: &str, keys: &[&str]) -> Result<HashSet<String>> {
    let found: Vec<String> = sqlx::query_scalar(
        "SELECT r.source_key FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id
         WHERE r.source = $1 AND r.file = 'memberships' AND r.source_key = ANY($2) AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= platform.today(m.club_id))
           AND EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.amount_minor > 0 AND (l.ends_on IS NULL OR l.ends_on >= platform.today(m.club_id)))",
    )
    .bind(source)
    .bind(keys)
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

/// Memberships of a club, or that concern these people, that somebody pays for in the current system and that the last
/// complete import could not bring. True for one that Harbor bills all the same, as an earlier import left it.
async fn left_out(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Vec<(PayersApart, bool)>> {
    let (Some(club), Some(source)) = (about.club_id, about.source.as_deref()) else { return Ok(Vec::new()) };
    let rows: Vec<LeftOutRow> = sqlx::query_as(
        "WITH b AS (SELECT id, shares FROM platform.import_batch WHERE source = $2 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1),
           u AS MATERIALIZED (SELECT x.it, x.at FROM b CROSS JOIN LATERAL jsonb_array_elements(b.shares -> 'unbilled') WITH ORDINALITY x(it, at)),
           p AS (SELECT DISTINCT coalesce(their_file, file) AS file, coalesce(their_line, line) AS line, coalesce(club_keys, '{}') AS keys
             FROM platform.import_problem WHERE batch_id = (SELECT id FROM b) AND severity = 'refused'),
           k AS MATERIALIZED (SELECT keys, platform.clubs_of($2, keys) AS clubs FROM (SELECT DISTINCT keys FROM p) d)
         SELECT u.it, (SELECT b.name FROM platform.club b WHERE b.id = c.target_id AND b.id <> $1) AS other_club, coalesce(pl.name, 'Plan ' || nullif(u.it ->> 'plan', ''), 'No plan') AS plan,
           ARRAY(SELECT coalesce(p.first_name || ' ' || p.last_name, co.name, 'Number ' || (w.who ->> 'key')) FROM jsonb_array_elements(u.it -> 'payers') WITH ORDINALITY w(who, at)
             LEFT JOIN platform.import_record h ON h.source = $2 AND h.file = w.who ->> 'file' AND h.source_key = w.who ->> 'key'
             LEFT JOIN people.person p ON p.id = h.target_id LEFT JOIN people.company co ON co.id = h.target_id ORDER BY w.at) AS payers,
           ARRAY(SELECT coalesce(p.first_name || ' ' || p.last_name, 'Number ' || w.key) FROM jsonb_array_elements_text(u.it -> 'covers') WITH ORDINALITY w(key, at)
             LEFT JOIN platform.import_record h ON h.source = $2 AND h.file = 'people' AND h.source_key = w.key LEFT JOIN people.person p ON p.id = h.target_id ORDER BY w.at) AS covers,
           ARRAY(SELECT h.target_id FROM (SELECT jsonb_array_elements_text(u.it -> 'covers') UNION SELECT w ->> 'key' FROM jsonb_array_elements(u.it -> 'payers') w WHERE w ->> 'file' = 'people') k(key)
             JOIN platform.import_record h ON h.source = $2 AND h.file = 'people' AND h.source_key = k.key) AS concerns
         FROM u
         LEFT JOIN platform.import_record c ON c.source = $2 AND c.file = 'clubs' AND c.source_key = u.it ->> 'club'
         LEFT JOIN platform.import_record l ON l.source = $2 AND l.file = 'plans' AND l.source_key = u.it ->> 'plan' LEFT JOIN catalog.plan pl ON pl.id = l.target_id
         -- One whose club cannot be told could be of any club, and one row can be about several.
         WHERE c.target_id = $1 OR c.target_id IS NULL OR u.at IN (SELECT o.at FROM u o CROSS JOIN LATERAL jsonb_array_elements(o.it -> 'rows') r(at_row)
           JOIN p ON p.file = r.at_row ->> 'file' AND p.line = (r.at_row ->> 'line')::bigint JOIN k ON k.keys = p.keys WHERE k.clubs IS NULL OR $1 = ANY(k.clubs))
         ORDER BY u.at",
    )
    .bind(club)
    .bind(source)
    .fetch_all(&mut *db)
    .await?;
    let keys: Vec<&str> = rows.iter().map(|r| r.it.0.it.id.as_str()).collect();
    let still = still_billed(db, source, &keys).await?;
    let mut out = Vec::new();
    for LeftOutRow { it: Held(LeftOut { it: u, why, rows }), other_club, plan, payers, covers, concerns } in rows {
        let billed = still.contains(&u.id);
        // One that names nobody could be anybody's.
        let nameless = payers.is_empty() && covers.is_empty();
        if !nameless && people.is_some_and(|p| !concerns.iter().any(|c| p.contains(c))) {
            continue;
        }
        // Without its lines, which are others in the next export although nothing changed.
        let same = Unbilled { lines: Vec::new(), ..u.clone() };
        let place = if u.id.is_empty() { rows.first().map(|r| format!("{} {}", r.file, r.line)) } else { None };
        let mark = serde_json::to_vec(&(&same, &place)).map_err(|e| Error::Broken(e.into()))?;
        let payer = match (payers.is_empty(), nameless) {
            (false, _) => payers.join(" or "),
            (true, false) => covers.join(" and "),
            _ => "Nobody it names".into(),
        };
        let apart = PayersApart {
            key: format!("left out {}", hex::encode(&Sha256::digest(mark)[..12])),
            membership_id: None,
            old_id: u.id,
            other_club,
            plan,
            payer,
            person_id: None,
            says: vec![NOBODY.into()],
            from: u.from,
            import_minor: if let [one] = u.prices[..] { Some(one) } else { None },
            import_currency: Some(u.currency.clone()).filter(|c| !c.is_empty()),
            import_state: None,
            harbor_minor: 0,
            harbor_state: "missing".into(),
            currency: u.currency,
            import: Vec::new(),
            harbor: Vec::new(),
            cause: u.cause,
            why: Some(why),
            rows,
            prices: u.prices,
            reason: None,
            reason_by: None,
        };
        out.push((apart, billed));
    }
    Ok(out)
}

/// The memberships of a club, or of these people there, on which the two do not agree, and those that nobody would bill.
pub(super) async fn all(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Vec<PayersApart>> {
    let mut out = in_harbor(db, about, people).await?;
    let left = left_out(db, about, people).await?;
    if !left.is_empty() {
        let mut said = reasons(db, about, "who_pays").await?;
        let at: HashMap<String, usize> = out.iter().enumerate().map(|(n, a)| (a.old_id.clone(), n)).collect();
        for (mut a, billed) in left {
            if let Some(n) = at.get(&a.old_id) {
                (out[*n].cause, out[*n].why, out[*n].rows, out[*n].prices) = (a.cause, a.why, a.rows, a.prices);
            } else if !billed {
                (a.reason, a.reason_by) = said.remove(&a.key).unzip();
                out.push(a);
            }
        }
    }
    // Those with one cause stand together.
    out.sort_by(|a, b| (a.reason.is_some(), !a.nobody_pays(), &a.cause).cmp(&(b.reason.is_some(), !b.nobody_pays(), &b.cause)));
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

    let today = settings::as_it_is(db, club).await?.today;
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
            membership_id: Some(m.id),
            old_id: m.old_id.clone(),
            other_club: None,
            plan: m.plan.clone(),
            payer: m.payer.clone(),
            person_id: m.person_id,
            says,
            from: Some(day),
            import_minor: there.map(|t| t.charged),
            import_state: there.map(|t| t.state.text().into()),
            import_currency: m.told.as_ref().map(|t| t.0.currency.clone()),
            harbor_minor: here.charged,
            harbor_state: here.state.text().into(),
            currency: m.currency.clone(),
            import: Vec::new(),
            harbor: Vec::new(),
            cause: None,
            why: None,
            rows: Vec::new(),
            prices: Vec::new(),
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

/// The memberships that nobody would bill, by their cause. Nothing when there is none.
fn by_nobody(open: &[&PayersApart]) -> Option<String> {
    let mut causes: Vec<(&str, Vec<&PayersApart>)> = Vec::new();
    for &a in open {
        let cause = a.cause.as_deref().unwrap_or_default();
        match causes.iter_mut().find(|c| c.0 == cause) {
            Some(c) => c.1.push(a),
            None => causes.push((cause, vec![a])),
        }
    }
    causes.sort_by_key(|c| std::cmp::Reverse(c.1.len()));
    let one = |(cause, of): &(&str, Vec<&PayersApart>)| {
        let a = of[0];
        let number = if a.old_id.is_empty() { String::new() } else { format!(" ({})", a.old_id) };
        let at = a.rows.iter().map(|r| format!("{} line {}", r.file, r.line)).collect::<Vec<_>>().join(", ");
        let there = a.other_club.as_ref().map(|c| format!(" at {c}")).unwrap_or_default();
        let name = format!("{} of {}{number}{there}, {at}", a.plan, a.payer);
        if of.len() == 1 { format!("{name}: {}", a.why.as_deref().unwrap_or(cause)) } else { format!("{} for one cause, such as {name}: {cause}", of.len()) }
    };
    let shown: Vec<String> = causes.iter().take(NAMED).map(one).collect();
    let more = if causes.len() > NAMED { format!(" And {} more causes.", causes.len() - NAMED) } else { String::new() };
    let head = if open.len() == 1 { "One membership is".into() } else { format!("{} memberships are", open.len()) };
    (!open.is_empty()).then(|| {
        format!("{head} paid for in your current system and not in Harbor, so nobody would be billed. {}{more} Correct the files and load them again, or say for each one why nobody pays.", shown.join(" "))
    })
}

/// What stands in the way as long as nobody has settled where the two differ. Nothing when they agree.
pub(super) fn in_words(all: &[PayersApart]) -> Option<String> {
    let (nobody, open): (Vec<&PayersApart>, Vec<&PayersApart>) = all.iter().filter(|a| a.reason.is_none()).partition(|a| a.nobody_pays());
    let nobody = by_nobody(&nobody);
    if open.is_empty() {
        return nobody;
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
    let shown: Vec<String> = open.iter().take(NAMED).map(|a| one(a)).collect();
    let more = if open.len() > NAMED { format!(" And {} more.", open.len() - NAMED) } else { String::new() };
    let head = if open.len() == 1 { "one membership".into() } else { format!("{} memberships", open.len()) };
    let differ = format!(
        "Harbor and the last complete import do not agree on who pays how much for {head}. {}{more} Correct each in Harbor, or keep what Harbor has and add a reason.",
        shown.join(" ")
    );
    Some(nobody.map_or_else(|| differ.clone(), |n| format!("{n} {differ}")))
}

/// Refuses while Harbor would bill others, or another amount, than the last complete import says, and nobody has said that this is right.
pub(super) async fn agree(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<()> {
    in_words(&all(db, about, people).await?).map_or(Ok(()), |why| Err(Error::conflict(why)))
}

/// Refuses a switch as long as something is open about who pays, for a club or for these people there.
pub(super) async fn settled(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<()> {
    shares::settled(db, about).await?;
    if let Some(why) = changes_since(db, about.source.as_deref(), people.is_none()).await? {
        return Err(Error::conflict(why));
    }
    balances::settled(db, about, people).await?;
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

async fn compared(db: &mut PgConnection, caller: &Caller, about: &MoveRow, turn: Option<&Turn>) -> Result<Apart> {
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
    let skipped = match caller.need("billing.read") {
        Ok(()) => skipped(db, about.source.as_deref()).await?,
        Err(_) => Vec::new(),
    };
    Ok(Apart { compared_with, old, newer, memberships, skipped })
}

/// Memberships on which Harbor and the last complete import do not agree who pays or how much, to set right in Harbor or to explain.
#[utoipa::path(get, path = "/v1/moves/{id}/who-pays", operation_id = "listPayersApart", tag = "Moving data", params(("id" = Uuid, Path), ApartFind), responses((status = 200, body = Apart)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ApartFind>) -> Result<Json<Apart>> {
    let mut db = app.pool.acquire().await?;
    let about = one_there(&mut db, &caller, &["billing.read"], id).await?;
    let at = about_turn(&mut db, id, q.turn).await?;
    Ok(Json(compared(&mut db, &caller, &about, at.as_ref()).await?))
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
    caller.bills_a_club().iter().try_for_each(|p| caller.need_any(&[p]))?;
    caller.proved_person()?;
    let Json(body) = body?;
    let why = Why { reason: body.reason.clone() }.text()?.to_string();
    let keys: HashSet<&str> = body.keys.iter().map(String::as_str).collect();
    if keys.is_empty() || keys.len() > TOGETHER {
        return Err(Error::invalid("keys", format!("Choose between 1 and {TOGETHER} memberships.")));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/who-pays"));
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM platform.move WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let about = one_there(tx, &caller, caller.bills_a_club(), id).await?;
    let at = about_turn(tx, id, body.turn).await?;
    let listed = compared(tx, &caller, &about, at.as_ref()).await?.memberships;
    let these: Vec<&PayersApart> = listed.iter().filter(|a| keys.contains(a.key.as_str())).collect();
    if these.len() != keys.len() {
        return Err(Error::conflict("Something changed since this list was read. Read it again."));
    }
    if these.len() > 1 && these.iter().any(|a| a.nobody_pays()) {
        return Err(Error::invalid("keys", "Nobody would bill these. Say why for one membership at a time, or correct what they have in common in the files."));
    }
    if these.iter().any(|a| a.says != these[0].says) {
        return Err(Error::invalid("keys", "Choose only memberships that differ for the same cause."));
    }
    let actor = caller.actor();
    let (all, together) = (these.len(), Uuid::now_v7());
    for (n, a) in these.into_iter().enumerate() {
        let mut what = json!({ "about": "who_pays", "key": a.key, "reason": why, "membership_id": a.membership_id, "old_id": a.old_id, "cause": a.says.join(" "), "other_club": a.other_club });
        if all > 1 {
            what["part_of"] = json!(together);
        }
        if all > 1 && n == 0 {
            what["count"] = json!(all);
        }
        explain(tx, id, ("who_pays", &a.key, &why), a.person_id, &actor, what).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &compared(tx, &caller, &about, at.as_ref()).await?)?;
    change.finish(&app, answer).await
}
