//! Reading a membership as dates, and writing what holds now back to its rows.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::{Built, Cadence, Change, Cover, Freeze, KEPT, Life, Price, Share, State, Term, What, build, within};
use harbor_core::zone::Zone;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::Known;
use crate::billing::corrections::first_day;
use crate::error::{Error, Result};

#[derive(Clone, Debug, FromRow)]
pub struct Row {
    pub id: Uuid,
    pub account_id: Uuid,
    pub plan_id: Uuid,
    pub club_id: Uuid,
    pub state: String,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub void_from: Option<NaiveDate>,
    pub commitment_ends_on: Option<NaiveDate>,
    pub billed_through: Option<NaiveDate>,
    pub next_on: Option<NaiveDate>,
    pub version: i32,
    pub currency: String,
    pub time_zone: String,
    plan: String,
    billing_cadence: String,
    people_covered: i32,
    notice_days: Option<i32>,
    life: Option<Json<Life>>,
    pub how: Option<String>,
    pub began_reason: Option<String>,
    pub began_by: Option<Value>,
    pub began_at: Option<DateTime<Utc>>,
    /// When Harbor first had it.
    pub added_at: DateTime<Utc>,
}

#[derive(Clone, Debug, FromRow, Deserialize)]
pub struct Stored {
    pub id: Uuid,
    pub membership_id: Uuid,
    pub number: i32,
    pub effective_on: NaiveDate,
    pub details: Json<What>,
    /// Why, in the words of whoever made it, or the name of the reason that was chosen.
    pub reason: String,
    pub reason_id: Option<Uuid>,
    pub reason_name: Option<String>,
    pub waived: bool,
    pub state: String,
    pub made_by: Value,
    pub made_at: DateTime<Utc>,
    pub undone_by: Option<Value>,
}

/// A membership with everything that was ever done to it.
#[derive(Clone, Debug)]
pub struct Record {
    pub row: Row,
    pub now: DateTime<Utc>,
    /// Today at its club.
    pub today: NaiveDate,
    pub start: Life,
    pub changes: Vec<Stored>,
    /// The first day of a freeze that came without dates.
    undated: Option<NaiveDate>,
    /// Its life with the prices of the files alone, when billed days keep another one.
    in_files: Option<Life>,
    /// Records of people and accounts that were made one with another. What was written
    /// before keeps its old id, and is read as the new one.
    now_known_as: Arc<HashMap<Uuid, Uuid>>,
}

/// The day it is at a club with this zone.
pub fn today_in(zone: &str, now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&Zone::of_club(zone)).date_naive()
}

pub async fn club_today(db: &mut PgConnection, club: Uuid) -> Result<NaiveDate> {
    let zone: Option<(String,)> = sqlx::query_as("SELECT time_zone FROM platform.club WHERE id = $1").bind(club).fetch_optional(db).await?;
    let (zone,) = zone.ok_or_else(|| Error::invalid("club_id", "There is no such club."))?;
    Ok(today_in(&zone, Utc::now()))
}

/// One membership, held for this transaction so that two changes cannot pass each other.
pub async fn open(db: &mut PgConnection, id: Uuid) -> Result<Record> {
    open_at(db, id, Utc::now()).await
}

pub async fn open_at(db: &mut PgConnection, id: Uuid, now: DateTime<Utc>) -> Result<Record> {
    let held: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut *db).await?;
    held.ok_or_else(|| Error::not_found("membership"))?;
    load(db, &[id], now).await?.pop().ok_or_else(|| Error::not_found("membership"))
}

pub async fn load(db: &mut PgConnection, ids: &[Uuid], now: DateTime<Utc>) -> Result<Vec<Record>> {
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT m.id, m.account_id, m.plan_id, m.club_id, m.state, m.starts_on, m.ends_on, m.void_from, m.commitment_ends_on, m.billed_through, m.next_on, m.version,
           a.currency::text AS currency, c.time_zone, p.name AS plan, p.billing_cadence, p.people_covered, catalog.term_at(p, m.club_id, 'notice_days') AS notice_days,
           s.life, s.how, s.reason AS began_reason, s.made_by AS began_by, s.made_at AS began_at, m.created_at AS added_at
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN platform.club c ON c.id = m.club_id JOIN catalog.plan p ON p.id = m.plan_id
         LEFT JOIN memberships.membership_start s ON s.membership_id = m.id
         WHERE m.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    // In the order they were asked for. An id that stands there twice counts where it comes first.
    let place: HashMap<Uuid, usize> = ids.iter().enumerate().rev().map(|(n, id)| (*id, n)).collect();
    rows.sort_by_key(|r| place.get(&r.id).copied());
    let mut changes: HashMap<Uuid, Vec<Stored>> = HashMap::new();
    for c in sqlx::query_as::<_, Stored>(
        "SELECT id, membership_id, number, effective_on, details, reason, reason_id,
           (SELECT r.name FROM memberships.reason r WHERE r.id = reason_id) AS reason_name, waived, state, increase_id, made_by, made_at, undone_by, undone_at
         FROM memberships.membership_change WHERE membership_id = ANY($1) ORDER BY membership_id, number",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?
    {
        changes.entry(c.membership_id).or_default().push(c);
    }
    // One that nobody changed yet is read from the rows it was moved in with.
    let fresh: Vec<Uuid> = rows.iter().filter(|r| r.life.is_none()).map(|r| r.id).collect();
    let mut brought = brought_in(db, &fresh).await?;
    let harbor_from = first_day(db, &fresh).await?;
    let now_known_as: HashMap<Uuid, Uuid> = sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT p.id, p.merged_into FROM people.person p WHERE p.merged_into IS NOT NULL
         UNION ALL SELECT a.id, a.merged_into FROM billing.account a WHERE a.merged_into IS NOT NULL",
    )
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    let now_known_as = Arc::new(now_known_as);
    Ok(rows
        .into_iter()
        .map(|mut row| {
            let today = today_in(&row.time_zone, now);
            let (start, undated, in_files) = match row.life.take() {
                Some(life) => (life.0, None, None),
                None => first_life(&row, brought.remove(&row.id).unwrap_or_default(), harbor_from.get(&row.id).copied(), today),
            };
            Record { now, today, start, undated, in_files, changes: changes.remove(&row.id).unwrap_or_default(), now_known_as: now_known_as.clone(), row }
        })
        .collect())
}

#[derive(Deserialize)]
struct Began {
    how: String,
    life: Life,
    reason: Option<String>,
    made_by: Value,
    made_at: DateTime<Utc>,
}

/// These as they stood each time they were given back to another system, with what was done to them until then.
pub async fn given_back(db: &mut PgConnection, now: &[Record]) -> Result<Vec<Record>> {
    let ids: Vec<Uuid> = now.iter().map(|r| r.row.id).collect();
    let rows: Vec<(Uuid, Json<Began>, Json<Vec<Stored>>)> =
        sqlx::query_as("SELECT membership_id, start, changes FROM platform.move_membership WHERE membership_id = ANY($1) ORDER BY at")
            .bind(ids)
            .fetch_all(db)
            .await?;
    let old = rows.into_iter().filter_map(|(id, Json(began), Json(changes))| {
        let mut r = now.iter().find(|r| r.row.id == id)?.clone();
        (r.start, r.changes, r.undated, r.in_files) = (began.life, changes, None, None);
        (r.row.how, r.row.began_reason, r.row.began_by, r.row.began_at) = (Some(began.how), began.reason, Some(began.made_by), Some(began.made_at));
        Some(r)
    });
    Ok(old.collect())
}

#[derive(Default)]
struct Brought {
    prices: Vec<Price>,
    dated: Vec<Price>,
    freezes: Vec<Freeze>,
    undated: Option<NaiveDate>,
    people: Vec<Cover>,
    shares: Vec<Share>,
}

/// The condition, for a membership `m` and its club, under which Harbor may change it. While another
/// system still runs a club's memberships, Harbor only follows them.
pub async fn run_here(db: &mut PgConnection) -> Result<&'static str> {
    let (known,): (bool,) = sqlx::query_as("SELECT to_regprocedure('platform.runner(uuid,text,uuid,uuid)') IS NOT NULL").fetch_one(db).await?;
    Ok(if known {
        "platform.runner(m.club_id, 'memberships', (SELECT person_id FROM billing.account WHERE id = m.account_id)) IS DISTINCT FROM 'there'"
    } else {
        "true"
    })
}

async fn brought_in(db: &mut PgConnection, ids: &[Uuid]) -> Result<HashMap<Uuid, Brought>> {
    let mut out: HashMap<Uuid, Brought> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    type PriceRow = (Uuid, NaiveDate, Option<NaiveDate>, i64, bool, bool);
    type FreezeRow = (Uuid, NaiveDate, Option<NaiveDate>, Option<String>, bool, Option<String>, i64);
    type CoverRow = (Uuid, NaiveDate, Option<NaiveDate>, Uuid, String);
    let prices: Vec<PriceRow> = sqlx::query_as(
        "SELECT membership_id, starts_on, NULL::date, amount_minor, false, false FROM memberships.membership_price_line WHERE membership_id = ANY($1) AND reason = 'imported'
         UNION ALL SELECT membership_id, starts_on, ends_on, amount_minor, true, coalesce(reason = $2, false) FROM memberships.brought_price WHERE membership_id = ANY($1)",
    )
    .bind(ids)
    .bind(KEPT)
    .fetch_all(&mut *db)
    .await?;
    for (id, from, to, amount_minor, dated, kept) in prices {
        let brought = out.entry(id).or_default();
        let reason = if kept {
            KEPT
        } else if dated {
            "set_before"
        } else {
            "imported"
        }
        .into();
        let price = Price { from, to, amount_minor, reason, note: None, approved_by: None, versions: vec![] };
        if dated { &mut brought.dated } else { &mut brought.prices }.push(price);
    }
    let freezes: Vec<FreezeRow> = sqlx::query_as(
        "SELECT membership_id, starts_on, ends_on, reason, undated, code, fee_minor FROM memberships.membership_freeze WHERE membership_id = ANY($1) ORDER BY starts_on",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    for (id, from, to, note, undated, code, fee_minor) in freezes {
        let brought = out.entry(id).or_default();
        if undated {
            brought.undated = Some(from);
        } else {
            // The end of the commitment that came with it counts its days already.
            brought.freezes.push(Freeze { from, to, code, fee_minor, extends: false, note });
        }
    }
    let people: Vec<CoverRow> = sqlx::query_as(
        "SELECT membership_id, starts_on, ends_on, person_id, role FROM memberships.membership_person WHERE membership_id = ANY($1) ORDER BY starts_on, id",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    for (id, from, to, person_id, role) in people {
        out.entry(id).or_default().people.push(Cover { person_id, role, from, to });
    }
    type ShareRow = (Uuid, NaiveDate, Option<NaiveDate>, Uuid, Uuid, String, i32);
    let shares: Vec<ShareRow> = sqlx::query_as(
        "SELECT s.membership_id, s.starts_on, s.ends_on, s.agreement_id, s.company_id, c.name, s.basis_points FROM memberships.membership_share s
         JOIN people.company c ON c.id = s.company_id WHERE s.membership_id = ANY($1) ORDER BY s.starts_on",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    for (id, from, to, agreement_id, company_id, company, basis_points) in shares {
        out.entry(id).or_default().shares.push(Share { from, to, agreement_id, company_id, company, basis_points: basis_points as u32 });
    }
    Ok(out)
}

/// How it was moved in, the first day of a freeze that came without dates, and the prices as the files have them when
/// billed days keep another one.
fn first_life(row: &Row, mut b: Brought, harbor_from: Option<NaiveDate>, today: NaiveDate) -> (Life, Option<NaiveDate>, Option<Life>) {
    let day = today.max(row.starts_on);
    let covered = b.freezes.iter().any(|f| within(f.from, f.to, day));
    // Without dates it began once the other system had nothing more to bill, so nobody is asked to pay for those days.
    // A bill from Harbor moves the last billed day on, and must not move the freeze.
    let began = harbor_from.or(row.billed_through.and_then(|b| b.succ_opt())).map_or(row.starts_on, |b| b.max(row.starts_on)).min(day);
    // The state is what the file said until Harbor worked out the next day. After that only the dates count.
    let undated = match row.next_on {
        _ if covered => None,
        None if row.state == "frozen" => Some(b.undated.unwrap_or(began)),
        None => None,
        Some(_) => b.undated,
    };
    let undated = undated.map(|from| b.freezes.iter().filter_map(|f| f.to?.succ_opt()).filter(|d| *d <= day).fold(from, NaiveDate::max));
    if let Some(from) = undated {
        let to = b.freezes.iter().filter(|f| f.from > from).filter_map(|f| f.from.pred_opt()).min();
        b.freezes.push(Freeze { from, to, code: None, fee_minor: 0, extends: false, note: None });
        b.freezes.sort_by_key(|f| f.from);
    }
    let life = Life {
        starts_on: row.starts_on,
        ends_on: row.ends_on,
        void_from: row.void_from,
        commitment_ends_on: row.commitment_ends_on,
        terms: vec![Term {
            from: row.starts_on,
            plan_id: row.plan_id,
            plan: row.plan.clone(),
            cadence: Cadence::read(&row.billing_cadence).unwrap_or(Cadence::Monthly),
            covers: row.people_covered.max(1) as u32,
            notice_days: row.notice_days.unwrap_or(0) as u32,
            club_id: row.club_id,
            account_id: row.account_id,
            currency: row.currency.clone(),
        }],
        prices: b.prices,
        extras: vec![],
        freezes: b.freezes,
        people: b.people,
        addons: vec![],
        shares: b.shares,
        charges: vec![],
        free: vec![],
    };
    let in_files = b.dated.iter().any(|p| p.reason == KEPT).then(|| {
        let dated = b.dated.iter().filter(|p| p.reason != KEPT).cloned().collect();
        life.clone().with_dated_prices(dated)
    });
    (life.with_dated_prices(b.dated), undated, in_files)
}

impl Record {
    pub fn live_changes(&self) -> Vec<Change> {
        self.changes
            .iter()
            .filter(|c| c.state != "undone")
            .map(|c| Change { id: c.id, number: c.number.into(), on: c.effective_on, what: c.details.0.clone() })
            .collect()
    }

    /// What it is on every day, by what is known now. Ids are as they were written.
    pub fn built(&self) -> Result<Built> {
        self.with(&self.live_changes())
    }

    pub fn with(&self, changes: &[Change]) -> Result<Built> {
        build(&self.start, changes).map_err(|r| Error::Broken(anyhow::anyhow!("membership {} cannot be read: change {}: {}", self.row.id, r.change, r.why)))
    }

    /// What billing works from, with this life in place of the one it has.
    pub fn known_as(&self, life: &Life) -> Known {
        Known { membership_id: self.row.id, version: self.row.version, billed_through: self.row.billed_through, life: self.current(life.clone()) }
    }

    pub fn known(&self, id: Uuid) -> Uuid {
        self.now_known_as.get(&id).copied().unwrap_or(id)
    }

    /// The same life with people and accounts under the ids they have now.
    pub fn current(&self, mut life: Life) -> Life {
        life.terms.iter_mut().for_each(|t| t.account_id = self.known(t.account_id));
        life.people.iter_mut().for_each(|p| p.person_id = self.known(p.person_id));
        life.people.sort_by_key(|p| (p.person_id, p.from));
        // Two records of one person may have been covered at once. That is one cover.
        let mut people: Vec<Cover> = Vec::with_capacity(life.people.len());
        for p in life.people {
            match people.last_mut() {
                Some(l) if l.person_id == p.person_id && l.to.is_none_or(|t| p.from <= t) => {
                    l.to = l.to.zip(p.to).map(|(a, b)| a.max(b));
                    if p.role == "holder" {
                        l.role = p.role;
                    }
                }
                _ => people.push(p),
            }
        }
        people.sort_by_key(|p| (p.from, p.role != "holder"));
        life.people = people;
        life
    }

    /// The id this person is written under in the changes of this membership.
    pub fn written_as(&self, life: &Life, on: NaiveDate, person: Uuid) -> Uuid {
        life.people_on(on).map(|p| p.person_id).find(|p| self.known(*p) == person).unwrap_or(person)
    }

    pub fn state(&self) -> State {
        match self.row.state.as_str() {
            "pending" => State::Pending,
            "frozen" => State::Frozen,
            "ended" => State::Ended,
            _ => State::Active,
        }
    }
}

/// Keeps how it stood before the first change, once.
pub async fn keep_start(db: &mut PgConnection, r: &Record, actor: &Value) -> Result<()> {
    if r.row.how.is_some() {
        return Ok(());
    }
    sqlx::query("INSERT INTO memberships.membership_start (membership_id, how, life, made_by) VALUES ($1, 'brought_in', $2, $3) ON CONFLICT DO NOTHING")
        .bind(r.row.id)
        .bind(Json(&r.start))
        .bind(actor)
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE memberships.membership_freeze SET undated = false WHERE membership_id = $1 AND undated").bind(r.row.id).execute(db).await?;
    Ok(())
}

/// The same for one that nobody changed in Harbor. The rows it was moved in with stay as they are,
/// because they say what is still ahead and the next file may correct them. Its version stays too:
/// nobody edited it.
pub async fn write_brought(db: &mut PgConnection, r: &Record, life: &Life) -> Result<i32> {
    let life = life.trimmed();
    let id = r.row.id;
    sqlx::query("DELETE FROM memberships.membership_freeze WHERE membership_id = $1 AND undated").bind(id).execute(&mut *db).await?;
    if let Some(f) = r.undated.and_then(|day| life.freezes.iter().find(|f| f.from == day)) {
        sqlx::query("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on, undated) VALUES ($1, $2, $3, $4, true)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(f.from)
            .bind(f.to)
            .execute(&mut *db)
            .await?;
    }
    // What billed days cost stands beside these prices, and the next file is compared with them.
    let in_files = r.in_files.as_ref().map(Life::trimmed);
    put(db, id, prices(in_files.as_ref().unwrap_or(&life), r.today.max(life.starts_on)), PRICES).await?;
    super::settle::is_right(db, id).await?;
    let (version,): (i32,) = sqlx::query_as(
        "UPDATE memberships.membership SET state = $2, next_on = coalesce($3, '9999-12-31'::date), updated_at = now() WHERE id = $1 RETURNING version",
    )
    .bind(id)
    .bind(life.state_on(r.today).text())
    .bind(life.next_turn(r.today))
    .fetch_one(db)
    .await?;
    Ok(version)
}

/// First what is gone, then what ends sooner or later, then what is new, so no two ever meet.
async fn put(db: &mut PgConnection, id: Uuid, rows: Vec<Value>, statements: &[&'static str]) -> Result<()> {
    let rows = Value::Array(rows);
    for sql in statements {
        sqlx::query(*sql).bind(id).bind(&rows).execute(&mut *db).await?;
    }
    Ok(())
}

/// The prices that hold or held by this day. One came with the last import, and the ones before it were set earlier.
fn prices(life: &Life, by: NaiveDate) -> Vec<Value> {
    let last = life.prices.iter().filter(|p| p.from <= by && p.reason == "imported").map(|p| p.from).max();
    let all = life.prices.iter().map(|p| (p, false)).chain(life.extras.iter().map(|p| (p, true)));
    all.filter(|(p, _)| p.from <= by)
        .map(|(p, for_a_while)| {
            let reason = if p.reason == "imported" && Some(p.from) != last { "set_before" } else { &p.reason };
            json!({ "id": Uuid::now_v7(), "amount_minor": p.amount_minor, "currency": life.term_on(p.from).currency, "reason": reason, "note": p.note,
                "approved_by": p.approved_by, "for_a_while": for_a_while, "starts_on": p.from, "ends_on": p.to })
        })
        .collect()
}

/// Writes what holds now to the rows everything else reads. Anything still ahead stays in the
/// changes, except the last day, which is worth knowing early. Returns the new version.
pub async fn write(db: &mut PgConnection, id: Uuid, life: &Life, changes_ahead: Option<NaiveDate>, today: NaiveDate) -> Result<i32> {
    let life = life.trimmed();
    let shown = today.max(life.starts_on);
    let term = life.term_on(shown);
    let state = life.state_on(today);
    let next = life.next_turn(today).into_iter().chain(changes_ahead).min();
    // The database keeps no last day before the first.
    let ends_on = life.ends_on.map(|e| e.max(life.starts_on));
    let (version,): (i32,) = sqlx::query_as(
        "UPDATE memberships.membership SET account_id = $2, plan_id = $3, club_id = $4, state = $5, ends_on = $6, void_from = $7, commitment_ends_on = $8,
           next_on = coalesce($9, '9999-12-31'::date), version = version + 1, updated_at = now() WHERE id = $1 RETURNING version",
    )
    .bind(id)
    .bind(term.account_id)
    .bind(term.plan_id)
    .bind(term.club_id)
    .bind(state.text())
    .bind(ends_on)
    .bind(life.void_from)
    .bind(life.commitment())
    .bind(next)
    .fetch_one(&mut *db)
    .await?;

    let people: Vec<Value> = life
        .people
        .iter()
        .filter(|p| p.from <= shown)
        .map(|p| json!({ "id": Uuid::now_v7(), "person_id": p.person_id, "role": p.role, "starts_on": p.from, "ends_on": p.to }))
        .collect();
    let freezes: Vec<Value> = life
        .freezes
        .iter()
        .map(|f| json!({ "id": Uuid::now_v7(), "starts_on": f.from, "ends_on": f.to, "reason": f.note, "code": f.code, "fee_minor": f.fee_minor }))
        .collect();
    let addons: Vec<Value> = life
        .addons
        .iter()
        .map(|a| {
            json!({ "id": a.id, "name": a.name, "amount_minor": a.amount_minor, "currency": life.term_on(a.from).currency, "cadence": a.cadence,
                "while_frozen": a.while_frozen, "starts_on": a.from, "ends_on": a.to })
        })
        .collect();
    let shares: Vec<Value> = life
        .shares
        .iter()
        .map(|s| json!({ "agreement_id": s.agreement_id, "company_id": s.company_id, "basis_points": s.basis_points, "starts_on": s.from, "ends_on": s.to }))
        .collect();
    for (rows, statements) in [(prices(&life, shown), PRICES), (people, PEOPLE), (freezes, FREEZES), (addons, ADDONS), (shares, SHARES)] {
        put(db, id, rows, statements).await?;
    }
    super::settle::is_right(db, id).await?;
    Ok(version)
}

const PRICES: &[&str] = &[
    "DELETE FROM memberships.membership_price_line l WHERE membership_id = $1 AND NOT EXISTS (
       SELECT 1 FROM jsonb_to_recordset($2) r(starts_on date, for_a_while boolean) WHERE r.starts_on = l.starts_on AND r.for_a_while = l.for_a_while)",
    "UPDATE memberships.membership_price_line l SET ends_on = r.ends_on, amount_minor = r.amount_minor, currency = r.currency, reason = r.reason, note = r.note, approved_by = r.approved_by
     FROM jsonb_to_recordset($2) r(starts_on date, ends_on date, for_a_while boolean, amount_minor bigint, currency text, reason text, note text, approved_by uuid)
     WHERE l.membership_id = $1 AND l.starts_on = r.starts_on AND l.for_a_while = r.for_a_while
       AND (l.ends_on, l.amount_minor, l.currency, l.reason) IS DISTINCT FROM (r.ends_on, r.amount_minor, r.currency::char(3), r.reason)",
    "INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, note, approved_by, for_a_while, starts_on, ends_on)
     SELECT id, $1, amount_minor, currency, reason, note, approved_by, for_a_while, starts_on, ends_on
     FROM jsonb_to_recordset($2) r(id uuid, amount_minor bigint, currency text, reason text, note text, approved_by uuid, for_a_while boolean, starts_on date, ends_on date)
     WHERE NOT EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = $1 AND l.starts_on = r.starts_on AND l.for_a_while = r.for_a_while)",
];
const PEOPLE: &[&str] = &[
    "DELETE FROM memberships.membership_person p WHERE membership_id = $1 AND NOT EXISTS (
       SELECT 1 FROM jsonb_to_recordset($2) r(person_id uuid, starts_on date) WHERE r.starts_on = p.starts_on AND r.person_id = p.person_id)",
    "UPDATE memberships.membership_person p SET ends_on = r.ends_on, role = r.role, version = version + 1, updated_at = now()
     FROM jsonb_to_recordset($2) r(person_id uuid, role text, starts_on date, ends_on date)
     WHERE p.membership_id = $1 AND p.starts_on = r.starts_on AND p.person_id = r.person_id AND (p.ends_on, p.role) IS DISTINCT FROM (r.ends_on, r.role)",
    "INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on, ends_on)
     SELECT id, $1, person_id, role, starts_on, ends_on FROM jsonb_to_recordset($2) r(id uuid, person_id uuid, role text, starts_on date, ends_on date)
     WHERE NOT EXISTS (SELECT 1 FROM memberships.membership_person p WHERE p.membership_id = $1 AND p.starts_on = r.starts_on AND p.person_id = r.person_id)",
];
const FREEZES: &[&str] = &[
    "DELETE FROM memberships.membership_freeze f WHERE membership_id = $1 AND NOT EXISTS (
       SELECT 1 FROM jsonb_to_recordset($2) r(starts_on date) WHERE r.starts_on = f.starts_on)",
    "UPDATE memberships.membership_freeze f SET ends_on = r.ends_on, version = version + 1, updated_at = now() FROM jsonb_to_recordset($2) r(starts_on date, ends_on date)
     WHERE f.membership_id = $1 AND f.starts_on = r.starts_on AND f.ends_on IS DISTINCT FROM r.ends_on",
    "INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on, reason, code, fee_minor)
     SELECT id, $1, starts_on, ends_on, reason, code, fee_minor FROM jsonb_to_recordset($2) r(id uuid, starts_on date, ends_on date, reason text, code text, fee_minor bigint)
     WHERE NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = $1 AND f.starts_on = r.starts_on)",
];
const ADDONS: &[&str] = &[
    "DELETE FROM memberships.membership_addon a WHERE membership_id = $1 AND NOT EXISTS (SELECT 1 FROM jsonb_to_recordset($2) r(id uuid) WHERE r.id = a.id)",
    "UPDATE memberships.membership_addon a SET ends_on = r.ends_on FROM jsonb_to_recordset($2) r(id uuid, ends_on date) WHERE a.membership_id = $1 AND a.id = r.id AND a.ends_on IS DISTINCT FROM r.ends_on",
    "INSERT INTO memberships.membership_addon (id, membership_id, name, amount_minor, currency, cadence, while_frozen, starts_on, ends_on)
     SELECT id, $1, name, amount_minor, currency, cadence, while_frozen, starts_on, ends_on
     FROM jsonb_to_recordset($2) r(id uuid, name text, amount_minor bigint, currency text, cadence text, while_frozen boolean, starts_on date, ends_on date) ON CONFLICT (id) DO NOTHING",
];
const SHARES: &[&str] = &[
    "DELETE FROM memberships.membership_share s WHERE membership_id = $1 AND NOT EXISTS (SELECT 1 FROM jsonb_to_recordset($2) r(starts_on date) WHERE r.starts_on = s.starts_on)",
    "UPDATE memberships.membership_share s SET ends_on = r.ends_on FROM jsonb_to_recordset($2) r(starts_on date, ends_on date)
     WHERE s.membership_id = $1 AND s.starts_on = r.starts_on AND s.ends_on IS DISTINCT FROM r.ends_on",
    "INSERT INTO memberships.membership_share (membership_id, agreement_id, company_id, basis_points, starts_on, ends_on)
     SELECT $1, agreement_id, company_id, basis_points, starts_on, ends_on
     FROM jsonb_to_recordset($2) r(agreement_id uuid, company_id uuid, basis_points int, starts_on date, ends_on date) ON CONFLICT (membership_id, starts_on) DO NOTHING",
];

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use sqlx::{AssertSqlSafe, PgPool, Row as _, query_scalar, raw_sql};

    use super::*;

    const ADA: Uuid = Uuid::from_u128(1);
    const BEN: Uuid = Uuid::from_u128(2);

    /// Forty memberships of Ada. Half of them cover Ben, whose record was made one with Ada's.
    async fn forty(db: &mut PgConnection) {
        raw_sql(AssertSqlSafe(format!(
            "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('{ADA}', 'Tidewater North', 'America/New_York', 'USD', 'US');
             INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ('{ADA}', 'Solo', 'monthly');
             INSERT INTO people.person (id, first_name, last_name) VALUES ('{ADA}', 'Ada', 'Moss'), ('{BEN}', 'Ada', 'Mos');
             UPDATE people.person SET merged_into = '{ADA}', status = 'closed' WHERE id = '{BEN}';
             INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ('{ADA}', '{ADA}', '{ADA}', 'USD');
             INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on)
               SELECT gen_random_uuid(), '{ADA}', '{ADA}', '{ADA}', 'active', date '2024-01-01' + n FROM generate_series(1, 40) n;
             INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on)
               SELECT gen_random_uuid(), id, 4900, 'USD', 'imported', starts_on FROM memberships.membership;
             INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on)
               SELECT gen_random_uuid(), id, CASE WHEN extract(day FROM starts_on)::int % 2 = 0 THEN '{BEN}'::uuid ELSE '{ADA}' END, 'holder', starts_on FROM memberships.membership;"
        )))
        .execute(db)
        .await
        .unwrap();
    }

    fn told(r: &Record) -> String {
        format!("{:?} {} {:?} {:?} {:?} {:?} {:?}", r.row, r.today, r.start, r.undated, r.changes, r.now_known_as, r.current(r.start.clone()))
    }

    #[sqlx::test(migrator = "crate::db::MIGRATIONS")]
    async fn many_are_read_in_the_order_they_were_asked_for(pool: PgPool) {
        let mut db = pool.acquire().await.unwrap();
        forty(&mut db).await;
        let now = Utc::now();
        assert!(load(&mut db, &[], now).await.unwrap().is_empty());
        assert!(load(&mut db, &[ADA], now).await.unwrap().is_empty(), "there is no such membership");

        let mut ids: Vec<Uuid> = query_scalar("SELECT id FROM memberships.membership ORDER BY md5(id::text)").fetch_all(&mut *db).await.unwrap();
        // Some twice, and some that do not exist.
        ids.splice(7..7, [ids[30], ADA, ids[2]]);
        ids.push(ids[0]);
        ids.push(BEN);
        let order: Vec<Uuid> = query_scalar("SELECT id FROM memberships.membership WHERE id = ANY($1) ORDER BY array_position($1, id)")
            .bind(&ids)
            .fetch_all(&mut *db)
            .await
            .unwrap();
        let read = load(&mut db, &ids, now).await.unwrap();
        assert_eq!(read.len(), 40);
        assert_eq!(read.iter().map(|r| r.row.id).collect::<Vec<_>>(), order);
        for r in &read {
            assert_eq!(told(r), told(&load(&mut db, &[r.row.id], now).await.unwrap()[0]), "alone or with others, it is the same");
            assert_eq!(r.known(BEN), ADA);
            assert_eq!(r.current(r.start.clone()).people[0].person_id, ADA);
        }
        assert_eq!(read.iter().filter(|r| r.start.people[0].person_id == BEN).count(), 20);
    }

    /// What is done once for each membership must not go through all the others.
    #[sqlx::test(migrator = "crate::db::MIGRATIONS")]
    async fn a_large_club_is_read_without_searching_the_list_for_each(pool: PgPool) {
        let mut db = pool.acquire().await.unwrap();
        forty(&mut db).await;
        let ids: Vec<Uuid> = query_scalar("SELECT id FROM memberships.membership").fetch_all(&mut *db).await.unwrap();
        let read = load(&mut db, &ids, Utc::now()).await.unwrap();
        assert!(read.iter().all(|r| Arc::ptr_eq(&r.now_known_as, &read[0].now_known_as)), "one list of merged records for all");

        let asked: Vec<String> =
            query_scalar("SELECT statement FROM pg_prepared_statements WHERE statement LIKE '%ANY($1)%'").fetch_all(&mut *db).await.unwrap();
        assert!(asked.iter().any(|q| q.contains("FROM memberships.membership m JOIN")), "{asked:?}");
        for q in asked {
            let plan = raw_sql(AssertSqlSafe(format!("EXPLAIN (GENERIC_PLAN, VERBOSE) {q}"))).fetch_all(&mut *db).await.unwrap();
            let plan: Vec<String> = plan.iter().map(|line| line.get(0)).collect();
            assert!(!plan.iter().any(|line| line.contains("array_position")), "{plan:?}");
        }
    }
}
