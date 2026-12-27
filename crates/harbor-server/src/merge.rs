//! Making two records of one person one. The old record stays, closed, and points at the one that
//! was kept, so its id goes on working everywhere.

use std::collections::{BTreeMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::schedule::{By, joining};
use crate::{emails, family, keeping, memberships, people};

#[derive(Serialize, FromRow, ToSchema)]
pub struct Side {
    pub id: Uuid,
    pub version: i32,
    pub first_name: String,
    pub last_name: String,
    pub preferred_name: Option<String>,
    pub birth_date: Option<NaiveDate>,
    pub category: Option<String>,
    pub home_club: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub address: Option<String>,
    pub joined_on: Option<NaiveDate>,
    pub created_at: DateTime<Utc>,
    pub memberships: i64,
    pub live_memberships: i64,
    pub household: Option<String>,
    pub ties: i64,
    pub notes: i64,
    pub old_ids: i64,
}

/// Something that has to be put right first, and the record where that is done.
#[derive(Serialize, ToSchema)]
pub struct MergeStop {
    pub text: String,
    pub person_id: Option<Uuid>,
    pub program_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct Pair {
    /// The record that would be kept.
    pub keep: Side,
    pub other: Side,
    /// What has to be put right first. Empty when they can be made one.
    pub stops: Vec<MergeStop>,
    /// What both have, and how it becomes once.
    pub settles: Vec<String>,
    /// Worth a second look, such as two different birth dates.
    pub doubts: Vec<String>,
    /// Emails of either that no person has decided about, when one of them holds rights over somebody else. Whoever reads
    /// one can use these rights afterwards, so `mergePeople` takes them in `emails` from whoever looked at them.
    pub undecided: Vec<String>,
}

const SIDE: &str = "SELECT p.id, p.version, p.first_name, p.last_name, p.preferred_name, p.birth_date, p.category, c.name AS home_club, p.joined_on, p.created_at,
    (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS email,
    (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'phone' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS phone,
    (SELECT concat_ws(', ', line1, city) FROM people.person_contact WHERE person_id = p.id AND kind = 'address' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS address,
    (SELECT count(DISTINCT m.id) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
      WHERE a.person_id = p.id OR EXISTS (SELECT 1 FROM memberships.membership_person WHERE membership_id = m.id AND person_id = p.id)) AS memberships,
    (SELECT count(DISTINCT m.id) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
      WHERE m.state <> 'ended' AND (a.person_id = p.id OR EXISTS (SELECT 1 FROM memberships.membership_person WHERE membership_id = m.id AND person_id = p.id))) AS live_memberships,
    (SELECT h.name FROM people.household_member m JOIN people.household h ON h.id = m.household_id WHERE m.person_id = p.id AND m.left_on IS NULL ORDER BY m.id LIMIT 1) AS household,
    (SELECT count(*) FROM people.relationship WHERE p.id IN (from_person_id, to_person_id) AND (ends_on IS NULL OR ends_on >= platform.today(NULL))) AS ties,
    (SELECT count(*) FROM people.person_note WHERE person_id = p.id) AS notes, (SELECT count(*) FROM people.person_external_ref WHERE person_id = p.id) AS old_ids
  FROM people.person p LEFT JOIN platform.club c ON c.id = p.home_club_id WHERE p.id = $1";

async fn pair(db: &mut PgConnection, keep: Uuid, other: Uuid) -> Result<Pair> {
    if keep == other {
        return Err(Error::invalid("other_id", "Choose a second record. This is the same one."));
    }
    let gone: Vec<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT id, merged_into FROM people.person WHERE id = ANY($1)").bind(vec![keep, other]).fetch_all(&mut *db).await?;
    if gone.len() < 2 {
        return Err(Error::not_found("person"));
    }
    if gone.iter().any(|g| g.1.is_some()) {
        return Err(Error::conflict("One of these was made one with another record already."));
    }
    let keep: Side = sqlx::query_as(SIDE).bind(keep).fetch_one(&mut *db).await?;
    let other: Side = sqlx::query_as(SIDE).bind(other).fetch_one(&mut *db).await?;
    let both: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT pl.name FROM memberships.membership_person a JOIN memberships.membership_person b ON b.membership_id = a.membership_id
         JOIN memberships.membership m ON m.id = a.membership_id JOIN catalog.plan pl ON pl.id = m.plan_id
         WHERE a.person_id = $1 AND b.person_id = $2 AND m.state <> 'ended' AND (a.ends_on IS NULL OR a.ends_on >= platform.today(m.club_id)) AND (b.ends_on IS NULL OR b.ends_on >= platform.today(m.club_id))",
    )
    .bind(keep.id)
    .bind(other.id)
    .fetch_all(&mut *db)
    .await?;
    let mut stops: Vec<MergeStop> = both
        .into_iter()
        .map(|(plan,)| MergeStop {
            text: format!("One {plan} membership covers both records. Take one of them off it first."),
            person_id: Some(keep.id),
            program_id: None,
        })
        .collect();
    let twice = joining::look(db, keep.id, other.id).await?;
    stops.extend(twice.stops.into_iter().map(|(text, program)| MergeStop { text, person_id: None, program_id: Some(program) }));
    let papers = keeping::twice(db, keep.id, other.id).await?;
    stops.extend(papers.stop.map(|(text, person)| MergeStop { text, person_id: Some(person), program_id: None }));
    let settles = [twice.settles, papers.settles].concat();
    let mut doubts = Vec::new();
    if let (Some(a), Some(b)) = (keep.birth_date, other.birth_date)
        && a != b
    {
        doubts.push(format!("Their birth dates differ: {a} and {b}."));
    }
    if let (Some(a), Some(b)) = (&keep.email, &other.email)
        && a.to_lowercase() != b.to_lowercase()
    {
        doubts.push(format!("Their emails differ: {a} and {b}."));
    }
    if keep.last_name.to_lowercase() != other.last_name.to_lowercase() {
        doubts.push(format!("Their last names differ: {} and {}.", keep.last_name, other.last_name));
    }
    doubts.extend(twice.doubts);
    // One that was decided for either of them is decided for both, since they are one person.
    let undecided: Vec<String> = sqlx::query_scalar(
        "SELECT e.email FROM unnest($1::uuid[]) who CROSS JOIN LATERAL people.emails_of(who) e
         WHERE EXISTS (SELECT 1 FROM unnest($1::uuid[]) h WHERE people.acts_for(h) <> '{}') GROUP BY e.email HAVING NOT bool_or(e.decided) ORDER BY e.email",
    )
    .bind(vec![keep.id, other.id])
    .fetch_all(db)
    .await?;
    Ok(Pair { keep, other, stops, settles, doubts, undecided })
}

/// Two records side by side, before they are made one.
#[utoipa::path(get, path = "/v1/people/{id}/merge/{other}", operation_id = "comparePeople", tag = "People", params(("id" = Uuid, Path), ("other" = Uuid, Path)),
    responses((status = 200, body = Pair), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn compare(State(app): State<App>, caller: Caller, Path((id, other)): Path<(Uuid, Uuid)>) -> Result<Json<Pair>> {
    caller.need("people.write")?;
    let mut db = app.pool.acquire().await?;
    Ok(Json(pair(&mut db, id, other).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Merge {
    pub other_id: Uuid,
    /// The version of the other record that was looked at.
    pub other_version: i32,
    /// What to take from the other record. Any of `first_name`, `last_name`, `preferred_name`,
    /// `birth_date`, `category`, `home_club`, `email`, `phone` and `address`.
    #[serde(default)]
    pub take: Vec<String>,
    /// What `comparePeople` has in `undecided`, once you looked at them and know that they are this person's.
    #[serde(default)]
    pub emails: Vec<String>,
    pub reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct Merged {
    pub id: Uuid,
    pub version: i32,
    /// How many rows moved, by table.
    #[schema(value_type = Object)]
    pub moved: BTreeMap<String, u64>,
}

const TAKE: &[&str] = &["first_name", "last_name", "preferred_name", "birth_date", "category", "home_club", "email", "phone", "address"];

/// Tables that need more than their person changed, or that are the record of the merge itself.
const BY_HAND: &[&str] = &[
    "people.person",
    "people.person_merge",
    "people.person_contact",
    "people.email_decision",
    "people.household_member",
    "people.relationship",
    "people.company_employee",
    "billing.account",
    "memberships.membership_person",
    "bookings.person_level",
    "bookings.team_member",
    "members.handle",
    "members.consent",
    "members.old_password",
    "members.signed_out",
];

/// Every column anywhere that points at this table, so an area added later is never forgotten.
pub(crate) async fn pointing_at(db: &mut PgConnection, table: &str) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT n.nspname || '.' || t.relname, a.attname::text FROM pg_constraint k JOIN pg_class t ON t.oid = k.conrelid JOIN pg_namespace n ON n.oid = t.relnamespace
         JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1]
         WHERE k.contype = 'f' AND k.confrelid = $1::regclass AND cardinality(k.conkey) = 1 AND t.relkind IN ('r', 'p') AND k.conparentid = 0 ORDER BY 1, 2",
    )
    .bind(table)
    .fetch_all(db)
    .await?)
}

/// Points rows at another id. Says which table is in the way when one of them cannot be moved.
async fn point(db: &mut PgConnection, moved: &mut BTreeMap<String, u64>, table: &str, column: &str, from: Uuid, to: Uuid) -> Result<()> {
    // Both names come from the database's own catalog.
    let sql = format!("UPDATE {table} SET {column} = $1 WHERE {column} = $2");
    match sqlx::query(fixed(sql)).bind(to).bind(from).execute(db).await {
        Ok(done) => {
            if done.rows_affected() > 0 {
                *moved.entry(table.into()).or_default() += done.rows_affected();
            }
            Ok(())
        }
        Err(sqlx::Error::Database(e)) if e.code().is_some_and(|c| c.starts_with("23") || c == "P0001") => {
            let what = table.split('.').next_back().unwrap_or(table).replace('_', " ");
            Err(Error::conflict(format!("Both records have a {what} that can only be there once. Put that right first.")))
        }
        Err(e) => Err(e.into()),
    }
}

async fn snapshot(db: &mut PgConnection, id: Uuid) -> Result<Value> {
    let (row,): (Value,) = sqlx::query_as(
        "SELECT to_jsonb(p) || jsonb_build_object('contacts', (SELECT coalesce(jsonb_agg(to_jsonb(c)), '[]') FROM people.person_contact c WHERE c.person_id = p.id),
           'households', (SELECT coalesce(jsonb_agg(to_jsonb(h)), '[]') FROM people.household_member h WHERE h.person_id = p.id),
           'relationships', (SELECT coalesce(jsonb_agg(to_jsonb(r)), '[]') FROM people.relationship r WHERE p.id IN (r.from_person_id, r.to_person_id)),
           'accounts', (SELECT coalesce(jsonb_agg(to_jsonb(a)), '[]') FROM billing.account a WHERE a.person_id = p.id))
         FROM people.person p WHERE p.id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    Ok(row)
}

/// Make two records one. Everything of the other record moves to this one, also what it owes, and its id goes on working. Only a person can.
#[utoipa::path(post, path = "/v1/people/{id}/merge", operation_id = "mergePeople", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = Merge,
    responses((status = 200, body = Merged), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn merge(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Merge>) -> Result<Answer> {
    caller.person()?;
    caller.need("people.write")?;
    // Whoever has either email can sign in as both afterwards, so no program does it and no screen left open.
    caller.just_proved()?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let reason = body.reason.trim().to_string();
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(Error::invalid("reason", "Say how you know they are one person, in up to 500 characters."));
    }
    if body.take.iter().any(|t| !TAKE.contains(&t.as_str())) {
        return Err(Error::invalid("take", format!("Choose from {}.", TAKE.join(", "))));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/people/{id}/merge {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let gone = body.other_id;
    // Whoever moves money holds the account first and then looks at the person, so the accounts come first here too.
    sqlx::query("SELECT id FROM billing.account WHERE person_id = ANY($1) ORDER BY id FOR UPDATE").bind(vec![id, gone]).execute(&mut **tx).await?;
    joining::hold(tx, id, gone).await?;
    hold_family(tx, id, gone).await?;
    let locked: Vec<(Uuid, i32)> =
        sqlx::query_as("SELECT id, version FROM people.person WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(vec![id, gone]).fetch_all(&mut **tx).await?;
    keeping::wait_for_wishes(tx, id, gone).await?;
    let both = pair(tx, id, gone).await?;
    let version = |p: Uuid| locked.iter().find(|l| l.0 == p).map(|l| l.1);
    if version(id) != Some(expected) || version(gone) != Some(body.other_version) {
        return Err(Error::stale());
    }
    if let Some(stop) = both.stops.into_iter().next() {
        return Err(Error::conflict(stop.text));
    }
    let actor = caller.actor();
    let before = json!({ "kept": snapshot(tx, id).await?, "gone": snapshot(tx, gone).await? });
    let mut moved = BTreeMap::new();

    sign_ins(tx, id, gone).await?;
    contacts(tx, &mut moved, id, gone, &body.take).await?;
    homes(tx, &mut moved, id, gone).await?;
    ties(tx, &mut moved, id, gone).await?;
    if !both.undecided.is_empty() {
        emails::seen(tx, &caller, id, &None, &body.emails).await?;
    }
    sqlx::query(
        "UPDATE people.company_employee e SET left_on = greatest(platform.today(NULL), added_on), version = version + 1, updated_at = now() WHERE person_id = $2 AND left_on IS NULL
         AND EXISTS (SELECT 1 FROM people.company_employee WHERE company_id = e.company_id AND person_id = $1 AND left_on IS NULL)",
    )
    .bind(id)
    .bind(gone)
    .execute(&mut **tx)
    .await?;
    point(tx, &mut moved, "people.company_employee", "person_id", gone, id).await?;

    // Memberships that knew both, now or before, are worked out again under the one id.
    let shared: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT DISTINCT a.membership_id FROM memberships.membership_person a JOIN memberships.membership_person b ON b.membership_id = a.membership_id WHERE a.person_id = $1 AND b.person_id = $2",
    )
    .bind(id)
    .bind(gone)
    .fetch_all(&mut **tx)
    .await?;
    let shared: Vec<Uuid> = shared.into_iter().map(|s| s.0).collect();
    memberships::keep_starts(tx, &shared, &actor).await?;
    sqlx::query("DELETE FROM memberships.membership_person WHERE person_id = $1 AND membership_id = ANY($2)")
        .bind(gone)
        .bind(&shared)
        .execute(&mut **tx)
        .await?;
    point(tx, &mut moved, "memberships.membership_person", "person_id", gone, id).await?;
    accounts(tx, &mut moved, &actor, id, gone).await?;
    let by = By::from(actor.clone());
    let freed = joining::settle(tx, &by, &mut moved, id, gone).await?;
    for (table, column) in pointing_at(tx, "people.person").await? {
        if !BY_HAND.contains(&table.as_str()) {
            point(tx, &mut moved, &table, &column, gone, id).await?;
        }
    }
    sqlx::query("UPDATE platform.import_record SET target_id = $1 WHERE target_id = $2 AND file = 'people'").bind(id).bind(gone).execute(&mut **tx).await?;

    let take = |field: &str| body.take.iter().any(|t| t == field);
    let (version,): (i32,) = sqlx::query_as(
        "UPDATE people.person k SET first_name = CASE WHEN $3 THEN g.first_name ELSE k.first_name END, last_name = CASE WHEN $4 THEN g.last_name ELSE k.last_name END,
           preferred_name = CASE WHEN $5 THEN g.preferred_name ELSE coalesce(k.preferred_name, g.preferred_name) END,
           birth_date = CASE WHEN $6 THEN g.birth_date ELSE coalesce(k.birth_date, g.birth_date) END, adult_said = coalesce(k.adult_said, g.adult_said), category = CASE WHEN $7 THEN g.category ELSE coalesce(k.category, g.category) END,
           home_club_id = CASE WHEN $8 THEN g.home_club_id ELSE coalesce(k.home_club_id, g.home_club_id) END,
           joined_on = least(k.joined_on, g.joined_on), version = greatest(k.version, g.version) + 1, updated_at = now()
         FROM people.person g WHERE k.id = $1 AND g.id = $2 RETURNING k.version",
    )
    .bind(id)
    .bind(gone)
    .bind(take("first_name"))
    .bind(take("last_name"))
    .bind(take("preferred_name"))
    .bind(take("birth_date"))
    .bind(take("category"))
    .bind(take("home_club"))
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("UPDATE people.person SET merged_into = $1 WHERE merged_into = $2").bind(id).bind(gone).execute(&mut **tx).await?;
    sqlx::query("UPDATE people.person SET merged_into = $1, status = 'closed', version = version + 1, updated_at = now() WHERE id = $2")
        .bind(id)
        .bind(gone)
        .execute(&mut **tx)
        .await?;
    memberships::people_became_one(tx, &shared).await?;
    joining::finish(tx, &by, id, freed).await?;

    let merge = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person_merge (id, kept_id, gone_id, before, choices, moved, reason, made_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(merge)
        .bind(id)
        .bind(gone)
        .bind(&before)
        .bind(json!(body.take))
        .bind(json!(moved))
        .bind(&reason)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let says = format!("With a second record of {} {}.", both.other.first_name, both.other.last_name);
    let after = json!({ "title": "Two records made one", "says": says, "reason": reason, "gone_id": gone, "moved": moved, "settled": both.settles });
    audit(tx, &actor, "person.merged", ("person", id), Some(id), None, Some(after)).await?;
    event(tx, &actor, "person.merged", ("person", id), version, json!({ "kept_id": id, "gone_id": gone })).await?;
    let answer = Answer::new(StatusCode::OK, version, &Merged { id, version, moved })?;
    change.finish(&app, answer).await
}

/// Takes both records and everybody they have a tie with, in the order everybody takes people, and then the ties. Whoever
/// changes one of these holds both of its ends, and a program from before that waits for the tie itself.
async fn hold_family(db: &mut PgConnection, id: Uuid, gone: Uuid) -> Result<()> {
    let mut held = HashSet::new();
    loop {
        let who: Vec<Uuid> = sqlx::query_scalar(
            "SELECT unnest(ARRAY[$1, $2]::uuid[]) UNION SELECT unnest(ARRAY[from_person_id, to_person_id]) FROM people.relationship WHERE from_person_id IN ($1, $2) OR to_person_id IN ($1, $2)",
        )
        .bind(id)
        .bind(gone)
        .fetch_all(&mut *db)
        .await?;
        if who.iter().all(|p| held.contains(p)) {
            return Ok(());
        }
        people::lock(db, &who).await?;
        sqlx::query("SELECT 1 FROM people.relationship WHERE from_person_id IN ($1, $2) OR to_person_id IN ($1, $2) ORDER BY id FOR UPDATE")
            .bind(id)
            .bind(gone)
            .execute(&mut *db)
            .await?;
        held.extend(who);
    }
}

/// Nobody stays signed in, since the record they are signed in to becomes more than it was. What they had set up
/// stood on one of the two alone, so they do that again.
async fn sign_ins(db: &mut PgConnection, id: Uuid, gone: Uuid) -> Result<()> {
    sqlx::query("SELECT members.end_sessions(p, 'person_merged') FROM unnest($1::uuid[]) p").bind(vec![id, gone]).execute(&mut *db).await?;
    // A password that worked once in the system the club comes from never works a second time.
    sqlx::query(
        "INSERT INTO members.old_password AS o (person_id, tries, worked_at) SELECT $1, tries, worked_at FROM members.old_password WHERE person_id = $2
         ON CONFLICT (person_id) DO UPDATE SET tries = greatest(o.tries, excluded.tries), worked_at = coalesce(o.worked_at, excluded.worked_at)",
    )
    .bind(id)
    .bind(gone)
    .execute(&mut *db)
    .await?;
    for sql in [
        "DELETE FROM members.old_password WHERE person_id = $1",
        "DELETE FROM members.handle WHERE person_id = $1",
        "DELETE FROM members.consent WHERE person_id = $1",
    ] {
        sqlx::query(sql).bind(gone).execute(&mut *db).await?;
    }
    Ok(())
}

/// All contacts move. The kept record's own stay first, unless the other's was chosen.
async fn contacts(db: &mut PgConnection, moved: &mut BTreeMap<String, u64>, id: Uuid, gone: Uuid, take: &[String]) -> Result<()> {
    // Either record may be the one that somebody made up. The emails that move are told to the kept record's when
    // they arrive, and here the kept record's are told to the other's.
    sqlx::query(
        "WITH mine AS (SELECT DISTINCT lower(value) AS email FROM people.person_contact WHERE person_id = $1 AND kind = 'email' AND ended_at IS NULL),
           theirs AS (SELECT unnest(members.emails_before($2, '{}', NULL)) AS email)
         SELECT members.note_email($1, m.email, ARRAY(SELECT email FROM theirs EXCEPT SELECT email FROM mine)) FROM mine m WHERE m.email NOT IN (SELECT email FROM theirs)",
    )
    .bind(id)
    .bind(gone)
    .execute(&mut *db)
    .await?;
    // What was decided goes along with the email, and a decision for one of them is one for the person they are.
    sqlx::query(
        "INSERT INTO people.email_decision (person_id, email, decided_by, decided_at) SELECT $1, email, decided_by, decided_at FROM people.email_decision WHERE person_id = $2
         ON CONFLICT (person_id, email) DO NOTHING",
    )
    .bind(id)
    .bind(gone)
    .execute(&mut *db)
    .await?;
    // The same email or number twice is one.
    sqlx::query(
        "UPDATE people.person_contact g SET ended_at = now(), is_primary = false, version = version + 1, updated_at = now() WHERE person_id = $2 AND ended_at IS NULL AND kind <> 'address'
         AND EXISTS (SELECT 1 FROM people.person_contact WHERE person_id = $1 AND kind = g.kind AND lower(value) = lower(g.value) AND ended_at IS NULL)",
    )
    .bind(id)
    .bind(gone)
    .execute(&mut *db)
    .await?;
    let first: Vec<&str> = take.iter().map(String::as_str).filter(|t| ["email", "phone", "address"].contains(t)).collect();
    for kind in ["email", "phone", "address"] {
        let (winner, loser) = if first.contains(&kind) { (gone, id) } else { (id, gone) };
        sqlx::query(
            "UPDATE people.person_contact SET is_primary = false, version = version + 1, updated_at = now() WHERE person_id = $2 AND kind = $3 AND is_primary AND ended_at IS NULL
             AND EXISTS (SELECT 1 FROM people.person_contact WHERE person_id = $1 AND kind = $3 AND is_primary AND ended_at IS NULL)",
        )
        .bind(winner)
        .bind(loser)
        .bind(kind)
        .execute(&mut *db)
        .await?;
    }
    point(db, moved, "people.person_contact", "person_id", gone, id).await
}

async fn homes(db: &mut PgConnection, moved: &mut BTreeMap<String, u64>, id: Uuid, gone: Uuid) -> Result<()> {
    // In one household twice is in it once.
    sqlx::query(
        "UPDATE people.household_member g SET left_on = greatest(platform.today(NULL), joined_on), version = version + 1, updated_at = now() WHERE person_id = $2 AND left_on IS NULL
         AND EXISTS (SELECT 1 FROM people.household_member WHERE household_id = g.household_id AND person_id = $1 AND left_on IS NULL)",
    )
    .bind(id)
    .bind(gone)
    .execute(&mut *db)
    .await?;
    // The kept one leads a household the other led.
    sqlx::query(
        "UPDATE people.household_member k SET role = 'primary', version = k.version + 1, updated_at = now() FROM people.household h
         WHERE h.id = k.household_id AND h.primary_person_id = $2 AND k.person_id = $1 AND k.left_on IS NULL AND k.role <> 'primary'",
    )
    .bind(id)
    .bind(gone)
    .execute(&mut *db)
    .await?;
    point(db, moved, "people.household_member", "person_id", gone, id).await
}

async fn ties(db: &mut PgConnection, moved: &mut BTreeMap<String, u64>, id: Uuid, gone: Uuid) -> Result<()> {
    // A tie between the two is a tie with oneself. It stays with the old record and holds nothing.
    sqlx::query("UPDATE people.relationship SET rights = '{}', ends_on = greatest(platform.today(NULL) - 1, starts_on), version = version + 1, updated_at = now() WHERE $1 IN (from_person_id, to_person_id) AND $2 IN (from_person_id, to_person_id)")
        .bind(id)
        .bind(gone)
        .execute(&mut *db)
        .await?;
    for (mine, theirs) in [("from_person_id", "to_person_id"), ("to_person_id", "from_person_id")] {
        // The same tie to the same person twice becomes one with the rights of both, and is confirmed when both were.
        let join = format!(
            "WITH pairs AS (SELECT k.id, g.id AS gone, (k.confirmed OR k.rights = '{{}}') AND (g.confirmed OR g.rights = '{{}}') AS sure FROM people.relationship k
               JOIN people.relationship g ON g.{theirs} = k.{theirs} AND g.kind = k.kind WHERE k.{mine} = $1 AND g.{mine} = $2),
             made AS (UPDATE people.relationship k SET rights = (SELECT array_agg(DISTINCT x) FROM unnest(k.rights || g.rights) x), ends_on = CASE WHEN k.ends_on IS NULL OR g.ends_on IS NULL THEN NULL ELSE greatest(k.ends_on, g.ends_on) END,
               confirmed = false, version = k.version + 1, updated_at = now() FROM people.relationship g
             WHERE k.{mine} = $1 AND g.{mine} = $2 AND g.{theirs} = k.{theirs} AND g.kind = k.kind AND g.{theirs} <> $1
               AND (k.ends_on IS NULL OR k.ends_on >= platform.today(NULL)) AND (g.ends_on IS NULL OR g.ends_on >= platform.today(NULL)) RETURNING k.id, g.id AS gone)
             SELECT gone, id, sure FROM made JOIN pairs USING (id, gone)"
        );
        let double: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(fixed(join)).bind(id).bind(gone).fetch_all(&mut *db).await?;
        sqlx::query("UPDATE people.relationship SET rights = '{}', ends_on = greatest(platform.today(NULL) - 1, starts_on), version = version + 1, updated_at = now() WHERE id = ANY($1)")
            .bind(double.iter().map(|d| d.0).collect::<Vec<_>>())
            .execute(&mut *db)
            .await?;
        let mut sure: Vec<Uuid> = double.iter().filter(|d| d.2).map(|d| d.1).collect();
        // The others go on under the kept record as they were.
        let others = format!("SELECT id FROM people.relationship WHERE {mine} = $2 AND {theirs} <> $1 AND confirmed");
        sure.extend(sqlx::query_scalar::<_, Uuid>(fixed(others)).bind(id).bind(gone).fetch_all(&mut *db).await?);
        let sql = format!("UPDATE people.relationship SET {mine} = $1, version = version + 1, updated_at = now() WHERE {mine} = $2 AND {theirs} <> $1");
        let n = sqlx::query(fixed(sql)).bind(id).bind(gone).execute(&mut *db).await?.rows_affected();
        family::sure(db, &sure).await?;
        *moved.entry("people.relationship".into()).or_default() += n;
    }
    Ok(())
}

/// An account at a club where the kept person has none simply changes hands. Where both have one,
/// everything moves to the kept one, and what was owed moves with a balanced entry in the ledger.
async fn accounts(db: &mut PgConnection, moved: &mut BTreeMap<String, u64>, actor: &Value, id: Uuid, gone: Uuid) -> Result<()> {
    let list: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT g.id, k.id FROM billing.account g LEFT JOIN billing.account k ON k.person_id = $1 AND k.club_id = g.club_id AND k.currency = g.currency WHERE g.person_id = $2 ORDER BY g.id",
    )
    .bind(id)
    .bind(gone)
    .fetch_all(&mut *db)
    .await?;
    let columns = pointing_at(db, "billing.account").await?;
    let mut both = Vec::new();
    for (old, kept) in list {
        let Some(kept) = kept else {
            sqlx::query("UPDATE billing.account SET person_id = $1 WHERE id = $2").bind(id).bind(old).execute(&mut *db).await?;
            *moved.entry("billing.account".into()).or_default() += 1;
            continue;
        };
        sqlx::query("UPDATE billing.payment_method SET is_default = false, version = version + 1, updated_at = now() WHERE account_id = $2 AND is_default AND EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = $1 AND is_default)")
            .bind(kept)
            .bind(old)
            .execute(&mut *db)
            .await?;
        both.push((old, kept));
    }
    // One card can be at several clubs and never with two payers, so these change hands together.
    let (old, kept): (Vec<Uuid>, Vec<Uuid>) = both.iter().copied().unzip();
    let ways =
        sqlx::query("UPDATE billing.payment_method m SET account_id = x.kept FROM unnest($1::uuid[], $2::uuid[]) x (old, kept) WHERE m.account_id = x.old")
            .bind(old)
            .bind(kept)
            .execute(&mut *db)
            .await?
            .rows_affected();
    if ways > 0 {
        *moved.entry("billing.payment_method".into()).or_default() += ways;
    }
    for (old, kept) in both {
        for (table, column) in &columns {
            // The ledger is only added to, an opening balance belongs to its entry, and a billing run keeps who was in it.
            if !["billing.account", "billing.ledger_entry", "billing.opening_balance", "billing.run_item"].contains(&table.as_str()) {
                point(db, moved, table, column, old, kept).await?;
            }
        }
        let owed: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT ledger_code, currency::text, sum(amount_minor)::bigint FROM billing.ledger_entry WHERE account_id = $1 GROUP BY 1, 2 HAVING sum(amount_minor) <> 0 ORDER BY 1, 2",
        )
        .bind(old)
        .fetch_all(&mut *db)
        .await?;
        let txn = Uuid::now_v7();
        for (code, currency, amount) in owed {
            for (account, amount) in [(old, -amount), (kept, amount)] {
                sqlx::query("INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor) VALUES ($1, $2, (SELECT platform.today(club_id) FROM billing.account WHERE id = $4), $3, $4, $5, $6, 'Two records of one person made one', $7)")
                    .bind(Uuid::now_v7())
                    .bind(txn)
                    .bind(&code)
                    .bind(account)
                    .bind(amount)
                    .bind(&currency)
                    .bind(actor)
                    .execute(&mut *db)
                    .await?;
            }
        }
        sqlx::query("UPDATE billing.account SET merged_into = $1 WHERE id = $2 OR merged_into = $2").bind(kept).bind(old).execute(&mut *db).await?;
    }
    Ok(())
}
