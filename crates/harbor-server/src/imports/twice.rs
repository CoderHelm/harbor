//! What keeps a file from making Harbor charge somebody by itself. A day that was billed stays billed, and a
//! new membership at a club that Harbor charges waits for a person, who also says whether it is one Harbor
//! has under another number.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{Datelike, Months, NaiveDate};
use harbor_core::check::{Checked, Row};
use harbor_core::format::HARBOR_SOURCE;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Counts, Import, Links, fetch};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::audit;
use crate::db::lock_key;
use crate::error::{Error, Problem, Result, Sent};
use crate::moves::handback::pair;
use crate::moves::owner::Reach;

/// A new membership at a club that Harbor charges.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct Arrival {
    /// Its number in the files.
    pub number: String,
    /// The number of one that covers the same person on the same plan and the same days, which may be this one.
    /// Its id in Harbor when it has no number there.
    pub other: Option<String>,
    pub person: String,
    pub plan: String,
    /// What Harbor would charge.
    pub amount_minor: i64,
    pub currency: String,
    /// `monthly`, `yearly` or `once`.
    pub cadence: String,
    pub starts_on: NaiveDate,
    /// The last billed day in the files. Without one Harbor charges from the day it begins.
    pub billed_through: Option<NaiveDate>,
    pub other_starts_on: Option<NaiveDate>,
    /// The other one, when it is in Harbor already.
    pub membership_id: Option<Uuid>,
}

/// A membership as the files have it.
struct Brief {
    /// Its place in the file.
    at: usize,
    club: String,
    payer: String,
    plan: String,
    starts: NaiveDate,
    ends: Option<NaiveDate>,
    ended: bool,
    billed: Option<NaiveDate>,
    /// The price, or one from `price_changes` when the usual one is nothing.
    amount: i64,
    currency: String,
    /// Everybody it covers.
    people: Vec<String>,
}

impl Brief {
    fn meets(&self, other: &Brief) -> bool {
        !self.ended && !other.ended && self.ends.is_none_or(|e| e >= other.starts) && other.ends.is_none_or(|e| e >= self.starts)
    }
}

/// What a person said about a number.
struct Said {
    same: bool,
    /// Empty when there was no other one to ask about.
    other: String,
    membership_id: Option<Uuid>,
}

/// The memberships of an import, and what was said about them.
pub(super) struct Listed {
    harbor: bool,
    rows: HashMap<String, Brief>,
    /// Who is covered, by the number of the row that says so.
    covered: HashMap<String, (String, String)>,
    said: HashMap<String, Said>,
    /// Names of people and plans, by file and number.
    names: HashMap<(&'static str, String), String>,
}

/// What is wrong with some rows, by their numbers.
#[derive(Default)]
pub(super) struct Found {
    pub refused: HashMap<String, (&'static str, String)>,
    /// The last billed day to write, where the row names an earlier one and a person said it is the same membership.
    pub billed: HashMap<String, NaiveDate>,
    pub waiting: Vec<Arrival>,
}

fn day(row: &Row, column: &str) -> Option<NaiveDate> {
    row.text(column)?.parse().ok()
}

impl Listed {
    pub async fn read(db: &mut PgConnection, checked: &Checked) -> Result<Self> {
        let file = |name: &str| checked.files.iter().find(|f| f.spec.name == name).map(|f| f.rows.as_slice()).unwrap_or_default();
        let text = |r: &Row, column: &str| r.text(column).unwrap_or_default().to_string();
        let mut rows: HashMap<String, Brief> = file("memberships")
            .iter()
            .enumerate()
            .filter_map(|(at, r)| {
                let brief = Brief {
                    at,
                    club: text(r, "club_id"),
                    payer: text(r, "payer_person_id"),
                    plan: text(r, "plan_id"),
                    starts: day(r, "starts_on")?,
                    ends: day(r, "ends_on"),
                    ended: r.text("state") == Some("ended"),
                    billed: day(r, "billed_through"),
                    amount: r.values.get("amount").and_then(Value::as_i64).unwrap_or(0),
                    currency: text(r, "currency"),
                    people: Vec::new(),
                };
                Some((r.id.clone(), brief))
            })
            .collect();
        for r in file("price_changes") {
            let later = r.values.get("amount").and_then(Value::as_i64).unwrap_or(0);
            if let Some(m) = r.text("membership_id").and_then(|m| rows.get_mut(m)).filter(|m| m.amount == 0) {
                m.amount = later;
            }
        }
        let mut covered = HashMap::new();
        for r in file("membership_people") {
            let (membership, person) = (text(r, "membership_id"), text(r, "person_id"));
            if let Some(m) = rows.get_mut(&membership) {
                m.people.push(person.clone());
            }
            covered.insert(r.id.clone(), (membership, person));
        }
        let said: Vec<(String, bool, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT source_key, (settled_by -> 'same')::boolean, coalesce(settled_by ->> 'other', ''), (settled_by ->> 'membership_id')::uuid FROM platform.incoming_change
             WHERE source = $1 AND file = 'memberships' AND fingerprint = $2 AND settled_at IS NOT NULL",
        )
        .bind(&checked.source)
        .bind(SAID)
        .fetch_all(db)
        .await?;
        let said = said.into_iter().map(|(key, same, other, membership_id)| (key, Said { same, other, membership_id })).collect();
        let mut names = HashMap::new();
        for (name, from, columns) in [
            ("people", "people", ["first_name", "last_name"].as_slice()),
            ("plans", "plans", ["name"].as_slice()),
            ("cadence", "plans", ["billing_cadence"].as_slice()),
        ] {
            for r in file(from) {
                names.insert((name, r.id.clone()), columns.iter().filter_map(|c| r.text(c)).collect::<Vec<_>>().join(" "));
            }
        }
        Ok(Self { harbor: checked.source == HARBOR_SOURCE, rows, covered, said, names })
    }

    /// The number a second one stands for, when both are in the files. Ids of Harbor are never another's number.
    fn stands_for<'a>(&'a self, number: &'a str) -> Option<&'a str> {
        let mut at = number;
        // Somebody can have said it of a third one too.
        for _ in 0..self.said.len() {
            match self.said.get(at) {
                Some(s) if s.same && s.other != number && (self.harbor || self.rows.contains_key(&s.other)) => at = &s.other,
                _ => break,
            }
        }
        (at != number).then_some(at)
    }

    /// Leaves out what is said a second time, and lets what points at it find the one it stands for.
    pub fn leave_out(&self, checked: &Checked, reach: &mut Reach, links: &mut Links) {
        for f in checked.files.iter().filter(|f| ["memberships", "membership_people", "membership_payers", "freezes", "price_changes"].contains(&f.spec.name)) {
            for r in &f.rows {
                let of = if f.spec.name == "memberships" { Some(r.id.as_str()) } else { r.text("membership_id") };
                if let Some(other) = of.and_then(|m| self.stands_for(m)) {
                    reach.leave_out(f.spec.name, r.id.clone());
                    if f.spec.name == "memberships" {
                        links.1.insert(r.id.clone(), other.to_string());
                    }
                }
            }
        }
    }

    /// Gives a membership in Harbor its new number, when a person said it is the same one and the files no longer have the old number.
    pub async fn renumber(&self, db: &mut PgConnection, source: &str, batch: Uuid, links: &mut Links) -> Result<()> {
        if self.harbor {
            return Ok(());
        }
        let listed: Vec<&String> = self.covered.keys().collect();
        for (number, said) in &self.said {
            if !said.same || !self.rows.contains_key(number) || self.rows.contains_key(&said.other) || links.find("memberships", number).is_some() {
                continue;
            }
            let Some(membership) = links.find("memberships", &said.other).or(said.membership_id) else { continue };
            let moved = sqlx::query(
                "UPDATE platform.import_record SET source_key = $3, gone_at = NULL, updated_at = now() WHERE source = $1 AND file = 'memberships' AND source_key = $2",
            )
            .bind(source)
            .bind(&said.other)
            .bind(number)
            .execute(&mut *db)
            .await?;
            if moved.rows_affected() == 0 {
                pair(db, source, "memberships", number, membership, batch).await?;
            }
            links.add("memberships", number.clone(), membership);
            for (row, (_, person)) in self.covered.iter().filter(|(_, c)| c.0 == *number) {
                let Some(person) = links.find("people", person) else { continue };
                let there: Option<(Uuid, Option<String>)> = sqlx::query_as(
                    "SELECT p.id, r.source_key FROM memberships.membership_person p LEFT JOIN platform.import_record r ON r.source = $1 AND r.file = 'membership_people' AND r.target_id = p.id
                     WHERE p.membership_id = $2 AND p.person_id = $3 AND p.ends_on IS NULL AND (r.source_key IS NULL OR r.source_key <> ALL($4))
                       AND NOT EXISTS (SELECT 1 FROM platform.import_record k WHERE k.source = $1 AND k.file = 'membership_people' AND k.source_key = $5) LIMIT 1",
                )
                .bind(source)
                .bind(membership)
                .bind(person)
                .bind(&listed)
                .bind(row)
                .fetch_optional(&mut *db)
                .await?;
                match there {
                    Some((_, Some(old))) => {
                        sqlx::query("UPDATE platform.import_record SET source_key = $3, gone_at = NULL, updated_at = now() WHERE source = $1 AND file = 'membership_people' AND source_key = $2")
                            .bind(source)
                            .bind(old)
                            .bind(row)
                            .execute(&mut *db)
                            .await?;
                    }
                    Some((id, None)) => pair(db, source, "membership_people", row, id, batch).await?,
                    None => {}
                }
            }
        }
        Ok(())
    }

    /// The last billed day a row names, or a later one of a row that is the same membership.
    fn billed(&self, number: &str) -> (Option<NaiveDate>, bool) {
        let own = self.rows.get(number).and_then(|r| r.billed);
        let other = self.said.keys().filter(|k| self.stands_for(k) == Some(number)).filter_map(|k| self.rows.get(k)?.billed).max();
        (own.max(other), other > own)
    }

    /// Looks at rows that are about to be written: their number, and what it is in Harbor when it is known.
    pub async fn look(&self, db: &mut PgConnection, source: &str, batch: Option<Uuid>, links: &Links, rows: &[(&str, Option<Uuid>)]) -> Result<Found> {
        let mut found = Found::default();
        let brief = |number: &str| self.rows.get(number);
        let told: Vec<Value> = rows
            .iter()
            .filter_map(|(number, id)| {
                let b = brief(number)?;
                let person = |p: &String| links.find("people", p);
                Some(json!({ "number": number, "id": id, "club_id": links.find("clubs", &b.club), "payer": person(&b.payer), "plan_id": links.find("plans", &b.plan),
                    "starts_on": b.starts, "ends_on": b.ends, "ended": b.ended, "people": b.people.iter().filter_map(person).collect::<Vec<_>>() }))
            })
            .collect();
        let told = Value::Array(told);

        let known: Vec<(String, Option<String>, NaiveDate)> = sqlx::query_as(
            "SELECT * FROM (
               SELECT r.number, (SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id), greatest(m.billed_through, (SELECT max(last_day) FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL),
                 (SELECT max(period_to) FROM billing.old_invoice WHERE membership_id = m.id), (SELECT max(period_to) FROM billing.old_payment WHERE membership_id = m.id),
                 (SELECT max(nullif(i.values ->> 'billed_through', '')::date) FROM platform.incoming_change i WHERE i.source = $2 AND i.file = 'memberships' AND i.source_key = r.number)) AS known
               FROM jsonb_to_recordset($1) r(number text, id uuid, club_id uuid, payer uuid) JOIN memberships.membership m ON m.id = r.id JOIN billing.account a ON a.id = m.account_id
               WHERE platform.billed_by_harbor(m.club_id, a.person_id) OR r.club_id IS NOT NULL AND platform.billed_by_harbor(r.club_id, r.payer)) x
             WHERE known IS NOT NULL",
        )
        .bind(&told)
        .bind(source)
        .fetch_all(&mut *db)
        .await?;
        for (number, payer, known) in known {
            let (says, raised) = self.billed(&number);
            if says.is_some_and(|s| s >= known) {
                found.billed.extend(says.filter(|_| raised).map(|s| (number, s)));
            } else if self.said.get(&number).is_some_and(|s| s.same) {
                found.billed.insert(number, known);
            } else {
                let says = says.map_or("no last billed day".into(), |d| d.to_string());
                let message = format!(
                    "The membership of {} is billed up to {known}, and the row says {says}. Harbor would bill those days again. If days were given back, give the member a credit in Harbor.",
                    payer.as_deref().unwrap_or("a company")
                );
                found.refused.insert(number, ("billed_through", message));
            }
        }

        // Where Harbor has nothing to charge yet, the system the files come from still does, until somebody says otherwise.
        let charged: Vec<Charged> = sqlx::query_as(
            "SELECT r.number, platform.today(r.club_id) AS today, (SELECT string_agg(first_name || ' ' || last_name, ', ' ORDER BY id) FROM people.person WHERE id = ANY(r.people)) AS people,
               p.name AS plan, p.billing_cadence AS cadence
             FROM jsonb_to_recordset($1) r(number text, id uuid, club_id uuid, payer uuid, plan_id uuid, people uuid[]) LEFT JOIN catalog.plan p ON p.id = r.plan_id
             WHERE r.id IS NULL AND r.club_id IS NOT NULL AND platform.billed_by_harbor(r.club_id, r.payer)
               AND (EXISTS (SELECT 1 FROM platform.run_by b WHERE b.club_id = r.club_id AND b.area = 'payments') OR billing.charged_here(r.club_id, $2))",
        )
        .bind(&told)
        .bind(batch)
        .fetch_all(&mut *db)
        .await?;
        if charged.is_empty() {
            return Ok(found);
        }
        for Charged { number, today, .. } in &charged {
            let Some(b) = brief(number) else { continue };
            let (says, raised) = self.billed(number);
            // A run looks one month back and no further.
            let first = today.with_day(1).unwrap_or(*today) - Months::new(1);
            if says.is_none() && b.amount > 0 && b.starts < *today && b.ends.is_none_or(|e| e >= first) {
                let message = format!(
                    "The membership of {} began on {}, and the row has no last billed day. Harbor would bill days that may be paid. Write the last day that was billed, or the day before it began when none was.",
                    self.name("people", &b.payer),
                    b.starts
                );
                found.refused.insert(number.clone(), ("billed_through", message));
            }
            found.billed.extend(says.filter(|_| raised).map(|s| (number.clone(), s)));
        }

        let charged: HashMap<String, Charged> = charged.into_iter().map(|c| (c.number.clone(), c)).collect();
        let here: Vec<(String, Uuid, String, String, NaiveDate)> = sqlx::query_as(
            "SELECT DISTINCT ON (r.number, m.id) r.number, m.id, coalesce(x.source_key, m.id::text), h.first_name || ' ' || h.last_name, m.starts_on
             FROM jsonb_to_recordset($1) r(number text, plan_id uuid, starts_on date, ends_on date, ended boolean, people uuid[])
             JOIN memberships.membership_person p ON p.person_id = ANY(r.people) AND (p.ends_on IS NULL OR p.ends_on >= r.starts_on) AND (r.ends_on IS NULL OR p.starts_on <= r.ends_on)
             JOIN memberships.membership m ON m.id = p.membership_id AND m.plan_id = r.plan_id AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= r.starts_on)
             JOIN people.person h ON h.id = p.person_id
             LEFT JOIN platform.import_record x ON x.source = $2 AND x.file = 'memberships' AND x.target_id = m.id
             WHERE r.number = ANY($3) AND NOT r.ended ORDER BY r.number, m.id, p.starts_on",
        )
        .bind(&told)
        .bind(source)
        .bind(charged.keys().cloned().collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
        let mut waiting: Vec<Arrival> = here
            .into_iter()
            // The files may say that the other one ends before this one begins.
            .filter(|(number, _, other, ..)| brief(other).zip(brief(number)).is_none_or(|(o, n)| o.meets(n)))
            .filter_map(|(number, id, other, person, day)| {
                Some(Arrival { other: Some(other), person, other_starts_on: Some(day), membership_id: Some(id), ..self.waiting(charged.get(&number)?)? })
            })
            .collect();
        waiting.extend(self.inside(&charged, links));
        // One that may be another is asked about as that. The rest only wait for somebody to say that Harbor charges them.
        waiting.extend(charged.values().filter_map(|c| self.waiting(c)));
        for d in waiting {
            let settled = self.said.get(&d.number).is_some_and(|s| match &d.other {
                Some(other) => s.other == *other || s.membership_id.is_some() && s.membership_id == d.membership_id,
                None => true,
            });
            if settled || found.waiting.iter().any(|f| f.number == d.number) || found.refused.contains_key(&d.number) {
                continue;
            }
            let message = match d.other.as_ref().zip(d.other_starts_on) {
                Some((other, day)) => format!(
                    "{} has {} already, as {other} from {day}. Say on this import whether {} is the same membership or a second one. Until then it stays out.",
                    d.person, d.plan, d.number
                ),
                None => format!("Harbor would charge for {} of {}. Say on this import that it should. Until then it stays out.", d.plan, d.person),
            };
            found.refused.insert(d.number.clone(), ("id", message));
            found.waiting.push(d);
        }
        // In the order of the file.
        found.waiting.sort_by_key(|d| brief(&d.number).map(|b| b.at));
        Ok(found)
    }

    fn name(&self, file: &'static str, id: &str) -> String {
        self.names.get(&(file, id.to_string())).cloned().unwrap_or_else(|| id.into())
    }

    /// A new membership that Harbor would charge for, before anything else is known of it.
    fn waiting(&self, c: &Charged) -> Option<Arrival> {
        let b = self.rows.get(&c.number).filter(|b| !b.ended && b.amount > 0)?;
        let known = b.people.iter().all(|p| self.names.contains_key(&("people", p.clone())));
        let people = || b.people.iter().map(|p| self.name("people", p)).collect::<Vec<_>>().join(", ");
        Some(Arrival {
            number: c.number.clone(),
            other: None,
            person: c.people.clone().filter(|_| !known).unwrap_or_else(people),
            plan: c.plan.clone().unwrap_or_else(|| self.name("plans", &b.plan)),
            amount_minor: b.amount,
            currency: b.currency.clone(),
            cadence: c.cadence.clone().unwrap_or_else(|| self.name("cadence", &b.plan)),
            starts_on: b.starts,
            billed_through: self.billed(&c.number).0.filter(|d| *d >= b.starts),
            other_starts_on: None,
            membership_id: None,
        })
    }

    /// The same inside the files, where neither has to be in Harbor yet. The later one of two is asked about.
    fn inside(&self, charged: &HashMap<String, Charged>, links: &Links) -> Vec<Arrival> {
        let mut by: HashMap<(&str, &str), Vec<&String>> = HashMap::new();
        for (number, b) in &self.rows {
            for person in &b.people {
                by.entry((person, &b.plan)).or_default().push(number);
            }
        }
        let mut out = Vec::new();
        for ((person, _), mut numbers) in by {
            numbers.sort_by_key(|n| self.rows[*n].at);
            for (n, number) in numbers.iter().enumerate().filter(|(_, n)| charged.contains_key(**n) && self.stands_for(n).is_none()) {
                let b = &self.rows[*number];
                let before = numbers[..n].iter().find(|o| **o != *number && self.stands_for(o).is_none() && self.rows[**o].meets(b));
                if let Some((other, waiting)) = before.zip(self.waiting(&charged[*number])) {
                    out.push(Arrival {
                        other: Some((*other).clone()),
                        person: self.name("people", person),
                        other_starts_on: Some(self.rows[*other].starts),
                        membership_id: links.find("memberships", other),
                        ..waiting
                    });
                }
            }
        }
        out.sort_by(|a, b| a.number.cmp(&b.number));
        out
    }
}

/// A new row at a club that Harbor charges, with what Harbor knows of its people and its plan.
#[derive(sqlx::FromRow)]
struct Charged {
    number: String,
    today: NaiveDate,
    people: Option<String>,
    plan: Option<String>,
    cadence: Option<String>,
}

/// Stands where a change that was set aside has its fingerprint, so there is one answer for each number.
const SAID: &str = "same or second";

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ArrivalChoice {
    pub number: String,
    /// The other number, when one was named.
    pub other: Option<String>,
    /// False when Harbor may charge for it. True when both are one membership. The old number then takes the new one, and the later last billed day stays.
    pub same: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ArrivalChoices {
    pub choices: Vec<ArrivalChoice>,
}

/// Say that Harbor charges for new memberships, or that one is the same as another under a new number. Then the files are checked again.
#[utoipa::path(post, path = "/v1/imports/{id}/arrivals", operation_id = "settleArrivals", tag = "Moving data", params(("id" = Uuid, Path)), request_body = ArrivalChoices,
    responses((status = 202, body = Import), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<ArrivalChoices>) -> Result<(StatusCode, Json<Import>)> {
    caller.need("imports.run")?;
    // It says whom Harbor charges.
    caller.proved_person()?;
    let Json(body) = body?;
    let import = fetch(&app, id).await?;
    let Some(source) = import.source.clone().filter(|_| ["ready", "done", "failed"].contains(&import.state.as_str())) else {
        return Err(Error::conflict("Check the files first."));
    };
    let asked: Vec<Arrival> = import.counts.iter().chain(import.preview.iter().flatten()).flat_map(|c: &Counts| c.waiting.clone()).collect();
    if body.choices.is_empty() {
        return Err(Error::invalid("choices", "Say it for one membership at least."));
    }
    let mut tx = app.pool.begin().await?;
    // A load goes by what was said when it began.
    if !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_xact_lock($1)").bind(lock_key(&format!("import {source}"))).fetch_one(&mut *tx).await? {
        return Err(Error::conflict("An import from this source is loading now. Wait for it to finish."));
    }
    for c in &body.choices {
        let Some(d) = asked.iter().find(|d| d.number == c.number && d.other == c.other) else {
            return Err(Error::invalid("choices", format!("{} is not waiting in this import.", c.number)));
        };
        if c.same && c.other.is_none() {
            return Err(Error::invalid("choices", format!("There is no other membership that {} could be.", c.number)));
        }
        let mut by = caller.actor();
        for (key, value) in [("same", json!(c.same)), ("other", json!(c.other)), ("membership_id", json!(d.membership_id))] {
            by[key] = value;
        }
        sqlx::query(
            "INSERT INTO platform.incoming_change AS i (id, source, file, source_key, values, fingerprint, batch_id, settled_at, settled_by) VALUES ($1, $2, 'memberships', $3, $4, $5, $6, now(), $7)
             ON CONFLICT (source, file, source_key, fingerprint) DO UPDATE SET values = excluded.values, batch_id = excluded.batch_id, settled_at = now(), settled_by = excluded.settled_by",
        )
        .bind(Uuid::now_v7())
        .bind(&source)
        .bind(&c.number)
        .bind(json!(d))
        .bind(SAID)
        .bind(id)
        .bind(by)
        .execute(&mut *tx)
        .await?;
        // What was said the other way round no longer counts.
        sqlx::query("UPDATE platform.incoming_change SET settled_at = NULL WHERE source = $1 AND file = 'memberships' AND source_key = $2 AND fingerprint = $3 AND settled_by ->> 'other' = $4")
            .bind(&source)
            .bind(&c.other)
            .bind(SAID)
            .bind(&c.number)
            .execute(&mut *tx)
            .await?;
        let action = if c.same { "import.same_membership" } else { "import.membership_allowed" };
        let after = json!({ "source": source, "number": d.number, "other": d.other, "with_id": d.membership_id, "amount_minor": d.amount_minor, "currency": d.currency });
        audit(&mut tx, &caller.actor(), action, ("import", id), None, None, Some(after)).await?;
    }
    let again = sqlx::query("UPDATE platform.import_batch SET state = 'checking', failure = NULL, updated_at = now() WHERE id = $1 AND (state = 'ready' OR state = 'failed' AND rows_done = 0)")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    if again > 0 {
        app.start(Job::Check(id)).await?;
    }
    Ok((StatusCode::ACCEPTED, Json(fetch(&app, id).await?)))
}
