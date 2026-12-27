//! What files bring that only a person decides: rights over somebody, another email for whoever holds rights, another
//! birth date, and that somebody is an adult or a child. Brought in by anybody else, such as a key, the rest is loaded
//! and these wait on the import's page.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::types::Json as Stored;
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::emails::TheirEmails;
use crate::error::{Error, Problem, Result, Sent};
use crate::{emails, family, imports, people};

/// The files that can bring something of the kind.
pub(crate) const ASKED: &[&str] = &["people", "contacts", "household_members", "relationships"];
/// How many are shown and settled at a time, so that whoever allows them has seen them.
const PAGE: i64 = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
struct Tie {
    from_person_id: Uuid,
    to_person_id: Uuid,
    kind: String,
    #[serde(default)]
    rights: Vec<String>,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
}
const TIE: &str = "SELECT id, from_person_id, to_person_id, kind, rights, starts_on, ends_on FROM people.relationship WHERE id = ANY($1) FOR UPDATE";

impl Tie {
    /// The tie that a row of the files describes.
    fn of(mut values: Value, usual: &HashMap<String, Vec<String>>) -> Result<Tie> {
        if values["rights"].is_null() {
            values["rights"] = json!(usual.get(values["kind"].as_str().unwrap_or_default()).cloned().unwrap_or_default());
        }
        Ok(serde_json::from_value(values)?)
    }

    /// Whether everything the other one allows is allowed by this one already.
    fn covers(&self, new: &Tie, today: NaiveDate) -> bool {
        let over = new.ends_on.is_some_and(|d| d < today);
        over || new.rights.is_empty()
            || self.from_person_id == new.from_person_id
                && self.to_person_id == new.to_person_id
                && new.rights.iter().all(|r| self.rights.contains(r))
                && self.starts_on.is_none_or(|d| d <= today || new.starts_on.is_some_and(|n| n >= d))
                && self.ends_on.is_none_or(|d| new.ends_on.is_some_and(|n| n <= d))
    }

    /// What stands until somebody decides: no more than both of them allow.
    fn until_then(before: Option<&Tie>, new: &Tie) -> Tie {
        let none = Tie { rights: Vec::new(), ..new.clone() };
        let Some(before) = before.filter(|b| b.from_person_id == new.from_person_id && b.to_person_id == new.to_person_id) else { return none };
        let starts_on = before.starts_on.max(new.starts_on);
        let ends_on = [before.ends_on, new.ends_on].into_iter().flatten().min();
        if ends_on.zip(starts_on).is_some_and(|(end, start)| end < start) {
            return none;
        }
        let rights = new.rights.iter().filter(|r| before.rights.contains(r)).cloned().collect();
        Tie { rights, starts_on, ends_on, ..new.clone() }
    }
}

struct Ask {
    stands: Value,
    wants: Value,
}

/// An email that somebody gets, and those they had.
struct NewEmail {
    contact: Uuid,
    person: Uuid,
    email: String,
    before: Vec<String>,
    /// They were here before this import began.
    known: bool,
}

/// What was taken out of rows before they are written, by the record it is about.
#[derive(Default)]
pub(crate) struct Held {
    asks: HashMap<Uuid, Ask>,
    /// The same in words, when whoever brings the files decides about them.
    allowed: Vec<Open>,
    /// People who count as children for something other than a date or what staff said.
    children: Vec<Uuid>,
    /// People who can sign in, or whom somebody holds rights over, and who count as adults for no more than that nothing
    /// says child. With whether they can sign in.
    adults: Vec<(Uuid, bool)>,
    emails: Vec<NewEmail>,
    said: Said,
}

/// An email in the files, with the contact it became and whose the files say it is.
type Email = (Uuid, Uuid, String);

/// What the files themselves say, for whoever decides about them. What is written can hold changes made in Harbor since,
/// and a row that is as it was may have been changed by somebody else, so neither tells what was sent.
#[derive(Default)]
pub(crate) struct Said {
    pub emails: Vec<Email>,
    pub ties: Vec<(Uuid, Value)>,
    /// The files are Harbor's own, so they repeat what stands here, whoever wrote it.
    pub own: bool,
}

impl Said {
    /// Harbor's own files say nothing new about an email or a right that is here already.
    async fn only_new(&mut self, db: &mut PgConnection) -> Result<()> {
        if !self.own || self.emails.is_empty() && self.ties.is_empty() {
            return Ok(());
        }
        let ids: Vec<Uuid> = self.emails.iter().map(|e| e.0).chain(self.ties.iter().map(|t| t.0)).collect();
        let here: HashSet<Email> =
            sqlx::query_as("SELECT id, person_id, lower(value) FROM people.person_contact WHERE id = ANY($1) AND kind = 'email' AND ended_at IS NULL")
                .bind(&ids)
                .fetch_all(&mut *db)
                .await?
                .into_iter()
                .collect();
        self.emails.retain(|e| !here.contains(e));
        let waits: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM people.relationship WHERE id = ANY($1) AND NOT confirmed AND rights <> '{}'").bind(&ids).fetch_all(db).await?;
        self.ties.retain(|t| !waits.contains(&t.0));
        Ok(())
    }
}

/// Rows that give more than the files say, since a change made in Harbor was set beside them. Nobody has said that, so
/// they wait like those of a key.
async fn more_than_said(db: &mut PgConnection, file: &str, rows: &[(Uuid, &mut Value)], said: &Said) -> Result<HashSet<Uuid>> {
    if file != "relationships" || rows.is_empty() {
        return Ok(HashSet::new());
    }
    let (usual, today) = (usual_rights(db).await?, crate::db::today(db, None).await?);
    let mut sent = HashMap::new();
    for (id, values) in &said.ties {
        sent.insert(*id, Tie::of(values.clone(), &usual)?);
    }
    let mut more = HashSet::new();
    for (id, values) in rows {
        let new = Tie::of((*values).clone(), &usual)?;
        if !sent.get(id).is_some_and(|s| s.covers(&new, today)) {
            more.insert(*id);
        }
    }
    Ok(more)
}

/// Whoever changes one of these people elsewhere at this moment is waited for, so that two changes cannot each see a child
/// and make an adult together. People come before their emails, places, ties and waiting rows everywhere, so that two who
/// want the same ones never wait for each other. `named` are those in the rows, and `rows` those that are here already.
pub(crate) async fn hold_people_of(db: &mut PgConnection, file: &str, named: &[Uuid], rows: &[Uuid]) -> Result<()> {
    if !ASKED.contains(&file) {
        return Ok(());
    }
    let mut held = HashSet::new();
    loop {
        // Two records can be made one while this waits, and then a row is somebody else's.
        let who = people_of(db, file, named, rows).await?;
        if who.iter().all(|p| held.contains(p)) {
            return Ok(());
        }
        people::lock(db, &who).await?;
        held.extend(who);
    }
}

async fn people_of(db: &mut PgConnection, file: &str, named: &[Uuid], rows: &[Uuid]) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT unnest($2::uuid[]) UNION SELECT unnest($3::uuid[]) WHERE $1 = 'people'
         UNION SELECT person_id FROM people.household_member WHERE $1 = 'household_members' AND id = ANY($3)
         UNION SELECT person_id FROM people.person_contact WHERE $1 = 'contacts' AND id = ANY($3)
         UNION SELECT unnest(ARRAY[from_person_id, to_person_id]) FROM people.relationship WHERE $1 = 'relationships' AND id = ANY($3)",
    )
    .bind(file)
    .bind(named)
    .bind(rows)
    .fetch_all(db)
    .await?)
}

/// Whose record a row is about: a tie, somebody's email, or else the person.
fn about(file: &str) -> &str {
    if ["relationships", "contacts"].contains(&file) { file } else { "people" }
}

/// Takes out of these rows what waits for a person, and leaves in its place what is there now. When whoever brings them
/// decides, the rows stay as they are, but for rights of somebody whose email no person has decided about, and rights that
/// no file says. Whom the rows are about is locked already.
pub(crate) async fn hold_back(
    db: &mut PgConnection,
    batch: Uuid,
    file: &str,
    rows: Vec<(Uuid, &mut Value)>,
    mut said: Said,
    decided_by: Option<&Value>,
) -> Result<Held> {
    if !ASKED.contains(&file) || rows.is_empty() && said.emails.is_empty() && said.ties.is_empty() {
        return Ok(Held::default());
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.0).chain(said.emails.iter().map(|s| s.0)).collect();
    let named = |column: &str| rows.iter().filter_map(|r| r.1[column].as_str()?.parse::<Uuid>().ok()).collect::<Vec<_>>();
    let who = people_of(db, file, &[named("person_id"), named("from_person_id"), named("to_person_id")].concat(), &ids).await?;
    let stand: Vec<(Uuid, bool, bool, bool)> = sqlx::query_as(
        "SELECT p.id, people.is_adult(p), people.could_sign_in(p), people.held_by(p.id) <> '{}' FROM people.person p WHERE p.id = ANY($1) AND $2 <> 'contacts' AND p.birth_date IS NULL AND p.adult_said IS NULL
           AND platform.person_runner(p.id, 'people') IS DISTINCT FROM 'here'",
    )
    .bind(&who)
    .bind(file)
    .fetch_all(&mut *db)
    .await?;
    let children = stand.iter().filter(|p| !p.1).map(|p| p.0).collect();
    let adults: Vec<(Uuid, bool)> = stand.iter().filter(|p| p.1 && (p.2 || p.3)).map(|p| (p.0, p.2)).collect();
    let unsure: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM unnest($1::uuid[]) id WHERE $2 = 'relationships' AND people.undecided_emails(id) <> '{}'")
        .bind(&who)
        .bind(file)
        .fetch_all(&mut *db)
        .await?;
    let holder = |row: &Value| row["from_person_id"].as_str().and_then(|p| p.parse().ok()).is_some_and(|p| unsure.contains(&p));
    let more = if decided_by.is_some() { more_than_said(db, file, &rows, &said).await? } else { HashSet::new() };
    said.only_new(db).await?;
    let (mut wait, decided): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(id, row)| decided_by.is_none() || holder(row) || more.contains(id));
    let mut copies: Vec<(Uuid, Value)> = decided.into_iter().map(|(id, row)| (id, row.clone())).collect();
    let mut decided: Vec<(Uuid, &mut Value)> = copies.iter_mut().map(|(id, row)| (*id, row)).collect();
    let mut new_emails = Vec::new();
    let asks = hold(db, batch, file, &mut wait, &mut new_emails).await?;
    let decided = hold(db, batch, file, &mut decided, &mut new_emails).await?;
    let allowed = in_words(db, batch, about(file), &decided).await?;
    if decided_by.is_none() {
        // What stands is said while the rows are written, since a sign-in ends the moment somebody becomes a child.
        sqlx::query("UPDATE people.person SET adult_said = true WHERE id = ANY($1)").bind(ids_of(&adults)).execute(&mut *db).await?;
    }
    Ok(Held { asks, allowed, children, adults, emails: new_emails, said })
}

async fn hold(db: &mut PgConnection, batch: Uuid, file: &str, rows: &mut [(Uuid, &mut Value)], new: &mut Vec<NewEmail>) -> Result<HashMap<Uuid, Ask>> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    match file {
        _ if rows.is_empty() => Ok(HashMap::new()),
        "relationships" => hold_ties(db, &ids, rows).await,
        "people" => hold_people(db, &ids, rows).await,
        "contacts" => hold_emails(db, batch, rows, new).await,
        _ => Ok(HashMap::new()),
    }
}

#[derive(FromRow)]
struct Standing {
    id: Uuid,
    #[sqlx(flatten)]
    tie: Tie,
}

/// What each kind of tie allows when the files do not say.
async fn usual_rights(db: &mut PgConnection) -> Result<HashMap<String, Vec<String>>> {
    let usual: Vec<(String, Vec<String>)> = sqlx::query_as("SELECT code, default_rights FROM people.relationship_kind").fetch_all(db).await?;
    Ok(usual.into_iter().collect())
}

async fn hold_ties(db: &mut PgConnection, ids: &[Uuid], rows: &mut [(Uuid, &mut Value)]) -> Result<HashMap<Uuid, Ask>> {
    let now: Vec<Standing> = sqlx::query_as(TIE).bind(ids).fetch_all(&mut *db).await?;
    let now: HashMap<Uuid, Tie> = now.into_iter().map(|n| (n.id, n.tie)).collect();
    let usual = usual_rights(db).await?;
    let today = crate::db::today(db, None).await?;
    let mut asks = HashMap::new();
    for (id, values) in rows {
        let new = Tie::of(values.clone(), &usual)?;
        let before = now.get(id);
        let nothing = Tie { rights: Vec::new(), ..new.clone() };
        if before.unwrap_or(&nothing).covers(&new, today) {
            continue;
        }
        let stands = Tie::until_then(before, &new);
        for (name, value) in [("rights", json!(stands.rights)), ("starts_on", json!(stands.starts_on)), ("ends_on", json!(stands.ends_on))] {
            values[name] = value;
        }
        asks.insert(*id, Ask { stands: json!(stands), wants: json!(new) });
    }
    Ok(asks)
}

/// Whoever reads the email of somebody who holds rights signs in as them, and acts for everybody they hold them over. One
/// that waits already, or was left out, goes on waiting when they hold none any more.
async fn hold_emails(db: &mut PgConnection, batch: Uuid, rows: &mut [(Uuid, &mut Value)], new: &mut Vec<NewEmail>) -> Result<HashMap<Uuid, Ask>> {
    #[derive(FromRow)]
    struct Found {
        id: Uuid,
        person: Uuid,
        email: String,
        before: Vec<String>,
        holds: bool,
        known: bool,
        now: Option<Value>,
        /// The row brought one before that nobody has allowed.
        waits: bool,
    }
    let mail: Vec<(Uuid, Uuid, String)> = rows
        .iter()
        .filter(|(_, v)| v["kind"] == "email")
        .filter_map(|(id, v)| Some((*id, v["person_id"].as_str()?.parse().ok()?, v["value"].as_str()?.to_lowercase())))
        .collect();
    let found: Vec<Found> = sqlx::query_as(
        "SELECT x.id, x.person, x.email, ARRAY(SELECT lower(c.value) FROM people.person_contact c WHERE c.person_id = p.id AND c.kind = 'email' AND c.ended_at IS NULL ORDER BY c.is_primary DESC, c.id) AS before,
           people.acts_for(p.id) <> '{}' OR EXISTS (SELECT 1 FROM platform.import_ask a WHERE a.file = 'relationships' AND a.settled_at IS NULL AND a.wants ->> 'from_person_id' = p.id::text)
             OR EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = p.id AND c.kind = 'email' AND lower(c.value) = x.email AND c.ended_at = c.created_at) AS holds,
           NOT EXISTS (SELECT 1 FROM platform.import_record r WHERE r.target_id = p.id AND r.file = 'people' AND r.batch_id = $1 AND r.target_version = 1) AS known, to_jsonb(t) AS now, coalesce(t.ended_at = t.created_at, false) AS waits
         FROM unnest($2::uuid[], $3::uuid[], $4::text[]) x(id, person, email) JOIN people.person p ON p.id = x.person
         LEFT JOIN people.person_contact t ON t.id = x.id
         WHERE (t.ended_at IS NULL OR t.ended_at = t.created_at)
           AND NOT EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = p.id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = x.email)",
    )
    .bind(batch)
    .bind(mail.iter().map(|m| m.0).collect::<Vec<_>>())
    .bind(mail.iter().map(|m| m.1).collect::<Vec<_>>())
    .bind(mail.iter().map(|m| m.2.as_str()).collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    let mut found: HashMap<Uuid, Found> = found.into_iter().map(|f| (f.id, f)).collect();
    let mut asks = HashMap::new();
    for (id, values) in rows {
        let Some(f) = found.remove(id) else { continue };
        if !f.holds {
            new.push(NewEmail { contact: *id, person: f.person, email: f.email, before: f.before, known: f.known });
            continue;
        }
        let wants = values.clone();
        match f.now.filter(|_| !f.waits) {
            // The row was something else before, and stays that.
            Some(now) => {
                for (name, value) in values.as_object_mut().into_iter().flatten() {
                    *value = now[name.as_str()].clone();
                }
            }
            None => {
                values["waits"] = json!(true);
                values["is_primary"] = json!(false);
            }
        }
        asks.insert(*id, Ask { stands: contact(values, values["waits"] == true), wants });
    }
    Ok(asks)
}

/// What has to be the same still when somebody allows another email.
fn contact(row: &Value, waits: bool) -> Value {
    json!({ "person_id": row["person_id"], "kind": row["kind"], "value": row["value"], "waits": waits })
}

async fn hold_people(db: &mut PgConnection, ids: &[Uuid], rows: &mut [(Uuid, &mut Value)]) -> Result<HashMap<Uuid, Ask>> {
    #[derive(FromRow, Default, Clone, Copy)]
    struct Now {
        id: Uuid,
        birth_date: Option<NaiveDate>,
        adult_said: Option<bool>,
        /// Whether the date in the row makes an adult of a child, or a child of somebody for whom that `matters`.
        turns: bool,
        /// Whether they can sign in, or somebody holds rights over them.
        matters: bool,
    }
    let dates: Vec<Option<NaiveDate>> = rows.iter().map(|(_, v)| v["birth_date"].as_str().and_then(|d| d.parse().ok())).collect();
    let now: Vec<Now> = sqlx::query_as(
        "SELECT p.id, p.birth_date, p.adult_said, coalesce(CASE WHEN people.of_age(x.born) THEN NOT people.is_adult(p) ELSE m.matters END, false) AND x.born IS NOT NULL AS turns, m.matters
         FROM people.person p JOIN unnest($1::uuid[], $2::date[]) x(id, born) ON x.id = p.id
         CROSS JOIN LATERAL (SELECT people.is_adult(p) AND (people.could_sign_in(p) OR people.held_by(p.id) <> '{}') AS matters) m",
    )
    .bind(ids)
    .bind(&dates)
    .fetch_all(db)
    .await?;
    let now: HashMap<Uuid, Now> = now.into_iter().map(|n| (n.id, n)).collect();
    let mut asks = HashMap::new();
    for ((id, values), born) in rows.iter_mut().zip(dates) {
        let (mut stands, mut wants) = (Map::new(), Map::new());
        let now = now.get(id).copied().unwrap_or_default();
        let (was, said) = (now.birth_date, now.adult_said);
        if was.is_some() && born != was || was.is_none() && now.turns {
            stands.insert("birth_date".into(), json!(was));
            wants.insert("birth_date".into(), json!(born));
            values["birth_date"] = json!(was);
        }
        let says = values["adult_said"].as_bool();
        if says == Some(true) && said != says || says == Some(false) && said != says && now.matters {
            stands.insert("adult_said".into(), json!(said));
            wants.insert("adult_said".into(), json!(says));
            values["adult_said"] = json!(said);
        }
        if !wants.is_empty() {
            asks.insert(*id, Ask { stands: stands.into(), wants: wants.into() });
        }
    }
    Ok(asks)
}

impl Held {
    /// Writes down what waits of the rows that were written, or who decided about it. What they say now takes the place
    /// of what earlier files said.
    pub(crate) async fn keep(
        self,
        db: &mut PgConnection,
        batch: Uuid,
        file: &str,
        written: &[(Uuid, &Value)],
        actor: &Value,
        decided_by: Option<&Value>,
    ) -> Result<()> {
        if !ASKED.contains(&file) {
            return Ok(());
        }
        let ids: Vec<Uuid> = written.iter().map(|w| w.0).collect();
        if about(file) != "people" {
            sqlx::query("DELETE FROM platform.import_ask WHERE target_id = ANY($1) AND settled_at IS NULL").bind(&ids).execute(&mut *db).await?;
        } else if file == "people" {
            let said: Vec<Uuid> = written.iter().filter(|w| !w.1["adult_said"].is_null()).map(|w| w.0).collect();
            sqlx::query("UPDATE platform.import_ask SET wants = wants - 'birth_date' - CASE WHEN target_id = ANY($2) THEN 'adult_said' ELSE '' END WHERE target_id = ANY($1) AND settled_at IS NULL")
                .bind(&ids)
                .bind(said)
                .execute(&mut *db)
                .await?;
            sqlx::query("DELETE FROM platform.import_ask WHERE target_id = ANY($1) AND settled_at IS NULL AND wants = '{}'")
                .bind(&ids)
                .execute(&mut *db)
                .await?;
        }
        let came: Vec<Value> = self
            .emails
            .iter()
            .filter(|e| e.known && ids.contains(&e.contact))
            .map(|e| {
                let before = (!e.before.is_empty()).then(|| json!({ "email": e.before.join(", ") }));
                line(e.person, before, json!({ "email": e.email, "reason": CAME, "with_id": batch }))
            })
            .collect();
        log(db, actor, "person.email_changed", batch, came).await?;
        for (target, ask) in self.asks.iter().filter(|a| ids.contains(a.0)) {
            put(db, batch, about(file), *target, ask).await?;
        }
        // Another category, place or tie can make an adult or a child of somebody too.
        let turned = |adult: bool| Ask { stands: json!({ "adult_said": !adult }), wants: json!({ "adult_said": adult }) };
        if let Some(by) = decided_by {
            decide_emails(db, batch, by, self.said.emails, &self.emails).await?;
            // The line about what was allowed tells of these already.
            let told = self.allowed.iter().filter(|a| a.file == "relationships" && ids.contains(&a.target_id)).map(|a| a.target_id).collect();
            decide_ties(db, batch, by, self.said.ties, &told).await?;
            let now: Vec<(Uuid, bool)> = sqlx::query_as(
                "SELECT p.id, people.is_adult(p) FROM people.person p WHERE p.id = ANY($1::uuid[] || $2::uuid[]) AND people.is_adult(p) = (p.id = ANY($1)) AND p.birth_date IS NULL AND p.adult_said IS NULL",
            )
            .bind(&self.children)
            .bind(ids_of(&self.adults))
            .fetch_all(&mut *db)
            .await?;
            let mut allowed: Vec<Open> = self.allowed.into_iter().filter(|a| ids.contains(&a.target_id)).collect();
            let adults: HashMap<Uuid, bool> = now.iter().copied().collect();
            let more = now.into_iter().map(|(id, adult)| (id, turned(adult))).collect();
            for mut open in in_words(db, batch, "people", &more).await? {
                let adult = adults.get(&open.target_id) == Some(&true);
                (open.grows, open.shrinks) = (adult, !adult);
                open.signs_in = self.adults.contains(&(open.target_id, true));
                allowed.push(open);
            }
            return decided(db, batch, by, allowed).await;
        }
        // They stay what they were until somebody says so.
        let grown: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE people.person p SET adult_said = false WHERE id = ANY($1) AND birth_date IS NULL AND adult_said IS NULL AND people.is_adult(p) RETURNING id",
        )
        .bind(&self.children)
        .fetch_all(&mut *db)
        .await?;
        let same: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE people.person p SET adult_said = NULL WHERE id = ANY($1) AND (birth_date IS NOT NULL OR (SELECT a.looks_adult FROM people.adult_now a WHERE a.person_id = p.id)) RETURNING id",
        )
        .bind(ids_of(&self.adults))
        .fetch_all(&mut *db)
        .await?;
        for id in grown {
            put(db, batch, "people", id, &turned(true)).await?;
        }
        for (id, _) in self.adults.iter().filter(|a| !same.contains(&a.0)) {
            put(db, batch, "people", *id, &turned(false)).await?;
        }
        Ok(())
    }
}

fn ids_of(people: &[(Uuid, bool)]) -> Vec<Uuid> {
    people.iter().map(|p| p.0).collect()
}

/// Whoever decides about files decides that every email in them belongs to whom they say, also one that was there before.
/// One that is on somebody else's record by now is not what the files say, so nothing is decided about it. Those that were
/// told as `new` already are not told again.
async fn decide_emails(db: &mut PgConnection, batch: Uuid, by: &Value, rows: Vec<Email>, new: &[NewEmail]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let decided: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "WITH live AS (SELECT c.person_id, x.email FROM unnest($2::uuid[], $3::uuid[], $4::text[]) x(id, person, email)
             JOIN people.person_contact c ON c.id = x.id AND c.person_id = x.person AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = x.email
             ORDER BY c.id FOR SHARE OF c),
           made AS (INSERT INTO people.email_decision (person_id, email, decided_by) SELECT DISTINCT person_id, email, $5::jsonb FROM live
             ON CONFLICT (person_id, email) DO NOTHING RETURNING person_id, email)
         SELECT m.person_id, m.email, NOT EXISTS (SELECT 1 FROM platform.import_record r WHERE r.target_id = m.person_id AND r.file = 'people' AND r.batch_id = $1 AND r.target_version = 1)
         FROM made m",
    )
    .bind(batch)
    .bind(rows.iter().map(|r| r.0).collect::<Vec<_>>())
    .bind(rows.iter().map(|r| r.1).collect::<Vec<_>>())
    .bind(rows.iter().map(|r| r.2.as_str()).collect::<Vec<_>>())
    .bind(by)
    .fetch_all(&mut *db)
    .await?;
    let told: HashSet<(Uuid, &str)> = new.iter().map(|e| (e.person, e.email.as_str())).collect();
    let lines = decided.iter().filter(|(person, email, known)| *known && !told.contains(&(*person, email.as_str()))).map(|(person, email, _)| {
        line(*person, None, json!({ "title": "Email confirmed", "says": format!("{email} is theirs."), "reason": CAME, "email": email, "with_id": batch }))
    });
    log(db, by, "person.email_decided", batch, lines.collect()).await
}

const CAME: &str = "It came with an import";

/// Whoever decides about files confirms the rights in them, where those that stand are no more than the files give. Those
/// that were `told` of already are not told again.
async fn decide_ties(db: &mut PgConnection, batch: Uuid, by: &Value, rows: Vec<(Uuid, Value)>, told: &HashSet<Uuid>) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let sql = "SELECT id, from_person_id, to_person_id, kind, rights, starts_on, ends_on FROM people.relationship
       WHERE id = ANY($1) AND NOT confirmed AND rights <> '{}' AND (ends_on IS NULL OR ends_on >= platform.today(NULL)) FOR UPDATE";
    let open: Vec<Standing> = sqlx::query_as(sql).bind(rows.iter().map(|r| r.0).collect::<Vec<_>>()).fetch_all(&mut *db).await?;
    if open.is_empty() {
        return Ok(());
    }
    let open: HashMap<Uuid, Tie> = open.into_iter().map(|o| (o.id, o.tie)).collect();
    let (usual, today) = (usual_rights(db).await?, crate::db::today(db, None).await?);
    let (mut quiet, mut told_now) = (Vec::new(), Vec::new());
    for (id, values) in rows {
        if let Some(now) = open.get(&id)
            && Tie::of(values, &usual)?.covers(now, today)
        {
            if told.contains(&id) { quiet.push(id) } else { told_now.push(id) }
        }
    }
    family::sure(db, &quiet).await?;
    family::confirm_ties(db, by, &told_now, &json!({ "reason": CAME, "with_id": batch })).await?;
    Ok(())
}

/// One line of the log, for `log`.
fn line(person: Uuid, before: Option<Value>, after: Value) -> Value {
    json!({ "id": Uuid::now_v7(), "person_id": person, "before": before, "after": after })
}

/// Writes many lines at once, since a load can have thousands.
async fn log(db: &mut PgConnection, actor: &Value, action: &str, batch: Uuid, lines: Vec<Value>) -> Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id, before, after)
         SELECT id, $1, $2, 'import', $3, person_id, before, after FROM jsonb_to_recordset($4) r(id uuid, person_id uuid, before jsonb, after jsonb)",
    )
    .bind(actor)
    .bind(action)
    .bind(batch)
    .bind(Value::Array(lines))
    .execute(db)
    .await?;
    Ok(())
}

/// Who decided about what came with a load, kept with it and written on the record of everybody it is about.
async fn decided(db: &mut PgConnection, batch: Uuid, by: &Value, all: Vec<Open>) -> Result<()> {
    if all.is_empty() {
        return Ok(());
    }
    let rows = all.iter().map(|a| json!({ "id": a.id, "file": a.file, "target_id": a.target_id, "stands": a.stands, "wants": a.wants })).collect();
    sqlx::query(
        "INSERT INTO platform.import_ask (id, batch_id, file, target_id, stands, wants, settled_at, settled_by)
         SELECT id, $1, file, target_id, stands, wants, now(), $2 FROM jsonb_to_recordset($3) r(id uuid, file text, target_id uuid, stands jsonb, wants jsonb)",
    )
    .bind(batch)
    .bind(json!({ "by": by, "allowed": true }))
    .bind(Value::Array(rows))
    .execute(&mut *db)
    .await?;
    let mut lines = Vec::new();
    for ask in &all {
        let after = json!({ "title": "Allowed with an import", "says": ask.says()?, "with_id": batch });
        lines.extend(ask.everybody().map(|p| line(p, None, after.clone())));
    }
    log(db, by, "import.allowed", batch, lines).await
}

async fn put(db: &mut PgConnection, batch: Uuid, file: &str, target: Uuid, ask: &Ask) -> Result<()> {
    sqlx::query(
        "INSERT INTO platform.import_ask AS a (id, batch_id, file, target_id, stands, wants) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (target_id) WHERE settled_at IS NULL DO UPDATE SET batch_id = excluded.batch_id, stands = a.stands || excluded.stands, wants = a.wants || excluded.wants",
    )
    .bind(Uuid::now_v7())
    .bind(batch)
    .bind(file)
    .bind(target)
    .bind(&ask.stands)
    .bind(&ask.wants)
    .execute(db)
    .await?;
    Ok(())
}

/// Nobody has to decide what makes no difference: that somebody is what they count as anyway, and a tie or an email the
/// other system does not have any more.
pub(crate) async fn drop_idle(db: &mut PgConnection, batch: Uuid) -> Result<()> {
    sqlx::query(
        "DELETE FROM platform.import_ask a USING platform.import_batch b WHERE b.id = $1 AND a.settled_at IS NULL AND (
           a.batch_id = b.id AND a.wants - 'adult_said' = '{}' AND EXISTS (SELECT 1 FROM people.person p WHERE p.id = a.target_id AND people.is_adult(p) = (a.wants ->> 'adult_said')::boolean)
           OR a.file <> 'people' AND EXISTS (SELECT 1 FROM platform.import_record r WHERE r.source = b.source AND r.file = a.file AND r.target_id = a.target_id AND r.gone_at IS NOT NULL))",
    )
    .bind(batch)
    .execute(db)
    .await?;
    Ok(())
}

// --------------------------------------------------------------------- routes

/// Somebody a waiting row is about, with what tells them from another of the same name.
#[derive(Serialize, ToSchema)]
pub struct AskPerson {
    pub id: Uuid,
    #[schema(example = "Ada Moss")]
    pub name: String,
    pub birth_date: Option<NaiveDate>,
    /// Their record came with this import.
    pub is_new: bool,
    /// Every email they can sign in with now, the main one first.
    pub emails: Vec<AskEmail>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskEmail {
    #[schema(example = "ada@example.com")]
    pub email: String,
    /// Whether a person at the club decided that it is theirs. Nobody did when a key or a feed brought it, or when
    /// Harbor cannot tell. Allowing rights for them decides it.
    pub decided: bool,
}

/// Something an import brought that waits for a person.
#[derive(Serialize, ToSchema)]
pub struct ImportAsk {
    pub id: Uuid,
    /// Whom it is about.
    pub person: AskPerson,
    /// Who gets rights over them, when it is about that. Look at their record too, since a name says little.
    pub holder: Option<AskPerson>,
    /// What it would change, in words.
    #[schema(example = "Ada Moss can book for and pay for Ben Moss.")]
    pub says: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AskFind {
    /// The id of the last one you have.
    pub after: Option<Uuid>,
}

#[derive(FromRow)]
struct Open {
    id: Uuid,
    file: String,
    target_id: Uuid,
    stands: Value,
    wants: Value,
    person_id: Uuid,
    person: String,
    person_born: Option<NaiveDate>,
    person_new: bool,
    /// Who holds the rights, when it is about a tie.
    holder_id: Option<Uuid>,
    holder: Option<String>,
    holder_born: Option<NaiveDate>,
    holder_new: Option<bool>,
    person_emails: Stored<Vec<AskEmail>>,
    holder_emails: Stored<Vec<AskEmail>>,
    /// Some of those they hold rights over, when it is about an email.
    acts_for: Vec<String>,
    /// It makes an adult of a child.
    grows: bool,
    /// It makes a child of an adult.
    shrinks: bool,
    signs_in: bool,
    /// Who would act for them then.
    held_by: Vec<String>,
}
const FIELDS: &str = "SELECT a.id, a.file, a.target_id, a.stands, a.wants, p.id AS person_id, p.first_name || ' ' || p.last_name AS person, p.birth_date AS person_born, p.created_at >= b.created_at AS person_new,
    h.id AS holder_id, h.first_name || ' ' || h.last_name AS holder, h.birth_date AS holder_born, h.created_at >= b.created_at AS holder_new,
    ARRAY(SELECT c.first_name || ' ' || c.last_name FROM people.person c WHERE a.file = 'contacts' AND c.id = ANY(people.acts_for(p.id)) ORDER BY 1 LIMIT 5) AS acts_for,
    (SELECT coalesce(jsonb_agg(e), '[]') FROM people.emails_of(p.id) e) AS person_emails, (SELECT coalesce(jsonb_agg(e), '[]') FROM people.emails_of(h.id) e) AS holder_emails,
    a.file = 'people' AND x.adult AND NOT people.is_adult(p) AS grows, a.file = 'people' AND NOT x.adult AND people.is_adult(p) AS shrinks, people.could_sign_in(p) AS signs_in,
    ARRAY(SELECT c.first_name || ' ' || c.last_name FROM people.person c WHERE c.id = ANY(people.held_by(p.id)) ORDER BY 1 LIMIT 5) AS held_by";
const WHOM: &str = "JOIN platform.import_batch b ON b.id = $1
  JOIN people.person p ON p.id = CASE a.file WHEN 'people' THEN a.target_id WHEN 'contacts' THEN (a.wants ->> 'person_id')::uuid ELSE (a.wants ->> 'to_person_id')::uuid END
  LEFT JOIN people.person h ON a.file = 'relationships' AND h.id = (a.wants ->> 'from_person_id')::uuid
  CROSS JOIN LATERAL (SELECT people.adult_with(p.id, CASE WHEN a.wants ? 'birth_date' THEN (a.wants ->> 'birth_date')::date ELSE p.birth_date END,
    CASE WHEN a.wants ? 'adult_said' THEN (a.wants ->> 'adult_said')::boolean ELSE p.adult_said END) AS adult) x";
/// Those of an import that are not settled, at these clubs.
fn open(more: &str) -> sqlx::AssertSqlSafe<String> {
    crate::db::fixed(format!(
        "{FIELDS} FROM platform.import_ask a {WHOM} WHERE a.batch_id = $1 AND a.settled_at IS NULL AND people.at_clubs(p.id, $2) AND (h.id IS NULL OR people.at_clubs(h.id, $2)) {more}"
    ))
}

/// The same for what nobody has to wait for, before it is written.
async fn in_words(db: &mut PgConnection, batch: Uuid, file: &str, asks: &HashMap<Uuid, Ask>) -> Result<Vec<Open>> {
    if asks.is_empty() {
        return Ok(Vec::new());
    }
    let rows = asks.iter().map(|(id, a)| json!({ "id": Uuid::now_v7(), "file": file, "target_id": id, "stands": a.stands, "wants": a.wants })).collect();
    let sql = format!("{FIELDS} FROM jsonb_to_recordset($2) a(id uuid, file text, target_id uuid, stands jsonb, wants jsonb) {WHOM}");
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(batch).bind(Value::Array(rows)).fetch_all(db).await?)
}

fn listed(emails: &[AskEmail]) -> String {
    emails.iter().map(|e| e.email.as_str()).collect::<Vec<_>>().join(", ")
}

impl Open {
    /// The emails of whoever would get the rights that no person has decided about.
    fn undecided(&self) -> Vec<String> {
        self.holder_emails.iter().filter(|e| !e.decided).map(|e| e.email.clone()).collect()
    }

    fn everybody(&self) -> impl Iterator<Item = Uuid> {
        [Some(self.person_id), self.holder_id].into_iter().flatten()
    }

    fn says(&self) -> Result<String> {
        let who = &self.person;
        if self.file == "relationships" {
            let tie: Tie = serde_json::from_value(self.wants.clone())?;
            let until = tie.ends_on.map_or(String::new(), |d| format!(", until {d}"));
            let also = match self.undecided().as_slice() {
                [] => String::new(),
                open => format!(
                    " Nobody has decided yet that {} {} theirs, and allowing this does.",
                    open.join(" and "),
                    if open.len() == 1 { "is" } else { "are" }
                ),
            };
            return Ok(format!("{} can {} {who}{until}.{also}", self.holder.as_deref().unwrap_or_default(), family::in_words(&tie.rights)));
        }
        if self.file == "contacts" {
            let acts = if self.acts_for.is_empty() { String::new() } else { format!(", who acts for {},", self.acts_for.join(", ")) };
            let now = if self.person_emails.is_empty() { "They have none now.".into() } else { format!("Now they have {}.", listed(&self.person_emails)) };
            return Ok(format!("{who}{acts} gets the email {}. {now}", self.wants["value"].as_str().unwrap_or_default()));
        }
        let date = |of: &Value| of.as_str().map(String::from);
        let mut parts = Vec::new();
        if self.wants.get("birth_date").is_some() {
            parts.push(match (date(&self.stands["birth_date"]), date(&self.wants["birth_date"])) {
                (Some(was), Some(new)) => format!("was born on {new}, not on {was}"),
                (Some(was), None) => format!("has no birth date in the files, and {was} in Harbor"),
                (None, Some(new)) => format!("was born on {new}"),
                (None, None) => "has no birth date".into(),
            });
        }
        if let Some(adult) = self.wants["adult_said"].as_bool() {
            parts.push(if adult { "is an adult in the files" } else { "is a child in the files" }.into());
        }
        let mut so = Vec::new();
        if self.grows {
            so.push("they would be an adult".to_string());
        }
        if self.shrinks && self.signs_in {
            so.push("they could not sign in any more".into());
        }
        if self.shrinks && !self.held_by.is_empty() {
            so.push(format!("{} could act for them", self.held_by.join(" and ")));
        }
        let so = if so.is_empty() { String::new() } else { format!(", so {}", so.join(", and ")) };
        Ok(format!("{who} {}{so}.", parts.join(", and ")))
    }

    fn shown(self) -> Result<ImportAsk> {
        let says = self.says()?;
        let person = AskPerson { id: self.person_id, name: self.person, birth_date: self.person_born, is_new: self.person_new, emails: self.person_emails.0 };
        let holder = self.holder_id.map(|id| AskPerson {
            id,
            name: self.holder.unwrap_or_default(),
            birth_date: self.holder_born,
            is_new: self.holder_new.unwrap_or_default(),
            emails: self.holder_emails.0,
        });
        Ok(ImportAsk { id: self.id, person, holder, says })
    }
}

/// Rights over somebody, emails of those who hold them, and birth dates that an import brought and that wait for a person to allow them, 100 at a time.
#[utoipa::path(get, path = "/v1/imports/{id}/waiting", operation_id = "importWaiting", tag = "Moving data", params(("id" = Uuid, Path), AskFind), responses((status = 200, body = [ImportAsk])))]
pub async fn waiting(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<AskFind>) -> Result<Json<Vec<ImportAsk>>> {
    caller.need("imports.run")?;
    let mine = caller.clubs("people.read")?;
    let rows: Vec<Open> = sqlx::query_as(open(&format!("AND a.id > $3 ORDER BY a.id LIMIT {PAGE}")))
        .bind(id)
        .bind(mine)
        .bind(q.after.unwrap_or(Uuid::nil()))
        .fetch_all(&app.pool)
        .await?;
    rows.into_iter().map(Open::shown).collect::<Result<Vec<_>>>().map(Json)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AsksSettled {
    /// Up to 100, as `importWaiting` gives them.
    pub ids: Vec<Uuid>,
    /// False leaves them out, and what is in Harbor stays.
    pub allow: bool,
    /// For rights: the emails of whoever gets them that nobody has decided about, as `importWaiting` gave them and you looked at them.
    #[serde(default)]
    pub emails: Vec<TheirEmails>,
}

#[derive(Serialize, ToSchema)]
pub struct AskProblem {
    pub id: Uuid,
    pub detail: String,
}

#[derive(Serialize, ToSchema)]
pub struct AsksDone {
    pub settled: i64,
    /// Those that wait on, with the reason.
    pub refused: Vec<AskProblem>,
}

/// Allow what waits of an import, or leave it out. Allowing rights also decides that the emails of whoever gets them are
/// theirs, so send those along. When one is missing, nothing is settled and the answer is `email_undecided`. A person who
/// signed in within the last ten minutes does this, at a club that knows everybody it is about.
#[utoipa::path(post, path = "/v1/imports/{id}/waiting", operation_id = "settleImportWaiting", tag = "Moving data", params(("id" = Uuid, Path)), request_body = AsksSettled,
    responses((status = 200, body = AsksDone), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AsksSettled>) -> Result<Answer> {
    caller.need("imports.run")?;
    let mine = caller.clubs("people.write")?;
    caller.proved_person()?;
    let Json(body) = body?;
    if body.ids.is_empty() || body.ids.len() as i64 > PAGE {
        return Err(Error::invalid("ids", format!("Choose between 1 and {PAGE}.")));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/imports/{id}/waiting")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let actor = caller.actor();
    // An import that writes the same rows again takes the people first too.
    let about: Vec<Uuid> = sqlx::query_scalar(
        "SELECT x::uuid FROM platform.import_ask a CROSS JOIN LATERAL unnest(ARRAY[a.wants ->> 'person_id', a.wants ->> 'from_person_id', a.wants ->> 'to_person_id',
           CASE a.file WHEN 'people' THEN a.target_id::text END]) x WHERE a.id = ANY($1) AND x IS NOT NULL",
    )
    .bind(&body.ids)
    .fetch_all(&mut **tx)
    .await?;
    people::lock(tx, &about).await?;
    sqlx::query("SELECT 1 FROM platform.import_ask WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&body.ids).execute(&mut **tx).await?;
    let open: Vec<Open> = sqlx::query_as(open("AND a.id = ANY($3) ORDER BY a.id")).bind(id).bind(&mine).bind(&body.ids).fetch_all(&mut **tx).await?;
    let mut done = Vec::new();
    let known: Vec<Uuid> = open.iter().map(|a| a.id).collect();
    let mut refused: Vec<AskProblem> = body
        .ids
        .iter()
        .filter(|id| !known.contains(id))
        .map(|id| AskProblem { id: *id, detail: "It is settled already, or your clubs do not know everybody it is about.".into() })
        .collect();
    for holder in open.iter().filter(|_| body.allow).filter_map(|a| a.holder_id) {
        let sent = body.emails.iter().find(|e| e.person_id == holder).map(|e| e.emails.as_slice()).unwrap_or_default();
        emails::shown(tx, holder, sent).await?;
    }
    for ask in open {
        if body.allow {
            // The rule about who runs a club's people holds here as it did for the import itself.
            let follows: bool =
                sqlx::query_scalar("SELECT coalesce(platform.person_runner($1, 'people') = 'there', false)").bind(ask.person_id).fetch_one(&mut **tx).await?;
            sqlx::query("SELECT set_config('harbor.follows', $1, true)").bind(if follows { "on" } else { "" }).execute(&mut **tx).await?;
            // What the database refuses for one of them leaves the others as they are.
            let mut one = Connection::begin(&mut **tx).await?;
            let made = match ask.file.as_str() {
                "relationships" => allow_tie(&mut one, &caller, &mine, &ask).await,
                "contacts" => allow_email(&mut one, &caller, &mine, &ask).await,
                _ => allow_person(&mut one, &caller, &ask).await,
            };
            match made {
                Ok(()) => one.commit().await?,
                Err(Error::Told(p)) => {
                    one.rollback().await?;
                    refused.push(AskProblem { id: ask.id, detail: p.detail });
                    continue;
                }
                Err(e) => return Err(e),
            }
        } else {
            let after = json!({ "title": "Left out of an import", "says": ask.says()?, "with_id": id });
            for person in ask.everybody() {
                audit(tx, &actor, "import.left_out", ("import", id), Some(person), None, Some(after.clone())).await?;
            }
        }
        done.push(ask.id);
    }
    sqlx::query("UPDATE platform.import_ask SET settled_at = now(), settled_by = $2 WHERE id = ANY($1)")
        .bind(&done)
        .bind(json!({ "by": actor, "allowed": body.allow }))
        .execute(&mut **tx)
        .await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &AsksDone { settled: done.len() as i64, refused })?).await
}

fn changed_since() -> Error {
    Error::conflict("It was changed in Harbor since. Leave it out, and make the change there.")
}

/// The next import still knows the record as the one it wrote.
async fn still_loaded(db: &mut PgConnection, file: &str, target: Uuid, was: i32, now: i32) -> Result<()> {
    sqlx::query("UPDATE platform.import_record SET target_version = $4 WHERE target_id = $2 AND file = $1 AND target_version = $3")
        .bind(file)
        .bind(target)
        .bind(was)
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

async fn allow_tie(tx: &mut PgConnection, caller: &Caller, mine: &Option<Vec<Uuid>>, ask: &Open) -> Result<()> {
    let (stands, wants): (Tie, Tie) = (serde_json::from_value(ask.stands.clone())?, serde_json::from_value(ask.wants.clone())?);
    let open = emails::undecided(tx, wants.from_person_id).await?;
    let before = family::tie(tx, ask.target_id).await?;
    let same = (before.from_person_id, before.to_person_id, before.ends_on) == (stands.from_person_id, stands.to_person_id, stands.ends_on)
        && before.rights.len() == stands.rights.len()
        && before.rights.iter().all(|r| stands.rights.contains(r));
    if !same {
        return Err(changed_since());
    }
    let holder = ask.holder.as_deref().unwrap_or_default();
    family::old_enough(tx, wants.from_person_id, holder, &wants.rights).await?;
    sqlx::query("UPDATE people.relationship SET rights = $2, starts_on = $3, ends_on = $4, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(ask.target_id)
        .bind(&wants.rights)
        .bind(wants.starts_on)
        .bind(wants.ends_on)
        .execute(&mut *tx)
        .await?;
    family::sure(tx, &[ask.target_id]).await?;
    let made = family::tie(tx, ask.target_id).await?;
    still_loaded(tx, &ask.file, ask.target_id, before.version, made.version).await?;
    let was = (!before.rights.is_empty()).then(|| json!({ "rights": before.rights, "ends_on": before.ends_on }));
    let (action, title) = if was.is_some() { ("relationship.changed", "Rights changed") } else { ("relationship.added", "Rights given") };
    family::tie_told(tx, caller, action, &made, was, title, ask.says()?).await?;
    emails::decide(tx, caller, wants.from_person_id, mine, &open, "Confirmed with rights from an import").await
}

async fn allow_email(tx: &mut PgConnection, caller: &Caller, mine: &Option<Vec<Uuid>>, ask: &Open) -> Result<()> {
    let person = people::profile(tx, ask.person_id, true).await?;
    let row: Option<(i32, Value, bool, bool)> = sqlx::query_as(
        "SELECT version, to_jsonb(c), ended_at IS NOT NULL AND ended_at = created_at, ended_at IS NOT NULL AND ended_at > created_at FROM people.person_contact c WHERE id = $1 FOR UPDATE",
    )
    .bind(ask.target_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (was, now, waits, over) = row.ok_or_else(changed_since)?;
    if over || person.status == "closed" || contact(&now, waits) != ask.stands {
        return Err(changed_since());
    }
    emails::all_agree(tx, caller, ask.person_id, mine).await?;
    let version = imports::write_contact(tx, &ask.wants).await?;
    let new = ask.wants["value"].as_str().unwrap_or_default().to_string();
    emails::keep(tx, ask.person_id, &[new], &caller.actor()).await?;
    still_loaded(tx, &ask.file, ask.target_id, was, version).await?;
    let version: i32 = sqlx::query_scalar("UPDATE people.person SET version = version + 1, updated_at = now() WHERE id = $1 RETURNING version")
        .bind(ask.person_id)
        .fetch_one(&mut *tx)
        .await?;
    still_loaded(tx, "people", ask.person_id, person.version, version).await?;
    let actor = caller.actor();
    let before = (!ask.person_emails.is_empty()).then(|| json!({ "email": listed(&ask.person_emails) }));
    let after = json!({ "email": ask.wants["value"], "reason": CAME });
    audit(tx, &actor, "person.email_changed", ("person", ask.person_id), Some(ask.person_id), before, Some(after)).await?;
    event(tx, &actor, "person.updated", ("person", ask.person_id), version, json!({ "changed": ["email"] })).await
}

async fn allow_person(tx: &mut PgConnection, caller: &Caller, ask: &Open) -> Result<()> {
    let before = people::profile(tx, ask.target_id, true).await?;
    let now = json!({ "birth_date": before.birth_date, "adult_said": before.adult_said });
    let asked = ask.wants.as_object().cloned().unwrap_or_default();
    if before.status == "closed" || asked.keys().any(|k| now.get(k) != ask.stands.get(k)) {
        return Err(changed_since());
    }
    let born: Option<NaiveDate> = match asked.get("birth_date") {
        Some(date) => serde_json::from_value(date.clone())?,
        None => before.birth_date,
    };
    let said = asked.get("adult_said").map_or(before.adult_said, Value::as_bool);
    sqlx::query("UPDATE people.person SET birth_date = $2, adult_said = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(ask.target_id)
        .bind(born)
        .bind(said)
        .execute(&mut *tx)
        .await?;
    let after = people::profile(tx, ask.target_id, false).await?;
    still_loaded(tx, &ask.file, ask.target_id, before.version, after.version).await?;
    let actor = caller.actor();
    let changed: Vec<&String> = asked.keys().collect();
    let was: Map<String, Value> = asked.keys().map(|k| (k.clone(), now[k].clone())).collect();
    event(tx, &actor, "person.updated", ("person", after.id), after.version, json!({ "changed": changed })).await?;
    let mut new = asked.clone();
    if new.contains_key("adult_said") {
        new.insert("reason".into(), json!(CAME));
    }
    let action = if asked.contains_key("birth_date") { "person.updated" } else { "person.adult_said" };
    audit(tx, &actor, action, ("person", after.id), Some(after.id), Some(was.into()), Some(new.into())).await
}
