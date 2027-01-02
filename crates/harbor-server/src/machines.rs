//! Desk computers, doors and gates: paired once, held to one club, and switched off when lost.

use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, Utc};
use harbor_core::access::{
    self as rules, AllowList, Device, EntriesTaken, EntryDecision, Listed, MachineAnswer, MachineCheck, MachineEntry, MachineReport, Paired, Phone, Place,
    SignedList,
};
use ring::signature::KeyPair;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::{Club, Found, MaybeClub, facts, may_enter, places, read, rule, signing, who};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, Secret, audit, begin_change, event};
use crate::connected::command;
use crate::connected::door::{self, Visit};
use crate::connected::pass;
use crate::error::{Error, Problem, Result, Sent};

/// A machine that has not been heard from for this long is not connected.
const QUIET_MINUTES: i64 = 5;

fn heard(last: Option<DateTime<Utc>>) -> bool {
    last.is_some_and(|t| Utc::now() - t < Duration::minutes(QUIET_MINUTES))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Machine {
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub point_id: Uuid,
    pub point: String,
    pub name: String,
    /// `desk`, `door` or `gate`.
    pub kind: String,
    pub kind_name: String,
    pub program_version: Option<String>,
    pub platform: Option<String>,
    #[sqlx(json)]
    pub devices: Vec<Device>,
    pub paired_at: Option<DateTime<Utc>>,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// When it last took the list of who may come in. Without a connection it goes by that list.
    pub list_at: Option<DateTime<Utc>>,
    /// After this it opens for nobody until it has a new list.
    pub list_until: Option<DateTime<Utc>>,
    /// `waiting` to be paired, `connected`, `quiet` or `off`.
    #[sqlx(default)]
    pub state: String,
    pub switched_off_at: Option<DateTime<Utc>>,
    pub switched_off_why: Option<String>,
    /// A pairing code is out and still works.
    pub pair_until: Option<DateTime<Utc>>,
}
const MACHINE: &str = "SELECT m.id, m.club_id, c.name AS club, m.point_id, p.name AS point, m.name, m.kind, k.name AS kind_name, m.program_version, m.platform, m.devices, m.paired_at,
    m.last_seen_at, m.list_at, m.list_until, m.switched_off_at, m.switched_off_why, CASE WHEN m.pair_expires_at > now() THEN m.pair_expires_at END AS pair_until
  FROM access.machine m JOIN platform.club c ON c.id = m.club_id JOIN access.point p ON p.id = m.point_id JOIN access.machine_kind k ON k.code = m.kind";

impl Machine {
    fn with_state(mut self) -> Self {
        self.state = match (self.switched_off_at, self.paired_at) {
            (Some(_), _) => "off",
            (_, None) => "waiting",
            _ if heard(self.last_seen_at) => "connected",
            _ => "quiet",
        }
        .into();
        self
    }
}

/// A machine, or a scanner or door that belongs to one, that does not work now.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct NotWorking {
    pub machine_id: Uuid,
    /// The machine, or what belongs to it.
    pub name: String,
    /// `quiet` when nobody heard from the machine for five minutes, or `broken` when the machine says that this does not answer it.
    pub why: String,
    /// When the machine was last heard from.
    pub last_seen_at: Option<DateTime<Utc>>,
}

/// How many machines a club has in use, and what of them does not work. What belongs to a quiet machine is not told apart.
pub async fn not_working(db: &mut PgConnection, club: Uuid) -> Result<(i64, Vec<NotWorking>)> {
    let sql = format!("{MACHINE} WHERE m.club_id = $1 AND m.paired_at IS NOT NULL AND m.switched_off_at IS NULL ORDER BY m.last_seen_at, m.id");
    let all: Vec<Machine> = sqlx::query_as(crate::db::fixed(sql)).bind(club).fetch_all(db).await?;
    let (count, mut quiet, mut broken) = (all.len() as i64, vec![], vec![]);
    for m in all {
        let of = |name: String, why: &str| NotWorking { machine_id: m.id, name, why: why.into(), last_seen_at: m.last_seen_at };
        if heard(m.last_seen_at) {
            broken.extend(m.devices.into_iter().filter(|d| !d.working).map(|d| of(d.name, "broken")));
        } else {
            quiet.push(of(m.name, "quiet"));
        }
    }
    quiet.append(&mut broken);
    Ok((count, quiet))
}

async fn machine(db: &mut PgConnection, id: Uuid) -> Result<Machine> {
    let row: Option<Machine> = sqlx::query_as(crate::db::fixed(format!("{MACHINE} WHERE m.id = $1"))).bind(id).fetch_optional(db).await?;
    Ok(row.ok_or_else(|| Error::not_found("machine"))?.with_state())
}

/// Every desk computer, door and gate. Those switched off come last.
#[utoipa::path(get, path = "/v1/access/machines", operation_id = "listMachines", tag = "Access", params(MaybeClub), responses((status = 200, body = Vec<Machine>)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<MaybeClub>) -> Result<Json<Vec<Machine>>> {
    let clubs = caller.clubs("access.manage")?;
    let rows: Vec<Machine> = sqlx::query_as(crate::db::fixed(format!(
        "{MACHINE} WHERE ($1::uuid IS NULL OR m.club_id = $1) AND ($2::uuid[] IS NULL OR m.club_id = ANY($2)) ORDER BY m.switched_off_at DESC NULLS FIRST, c.name, p.name, m.id"
    )))
    .bind(q.club_id)
    .bind(clubs)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(rows.into_iter().map(Machine::with_state).collect()))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewMachine {
    pub point_id: Uuid,
    pub name: String,
    /// `desk`, `door` or `gate`.
    pub kind: String,
}

/// The code to type into a machine, once.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct PairCode {
    pub machine_id: Uuid,
    /// Shown once.
    pub code: Option<Secret>,
    pub expires_at: DateTime<Utc>,
}

/// Letters and digits nobody confuses when reading them out. 32 of them, so every byte picks evenly.
fn pair_code() -> String {
    const PLAIN: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let bytes: [u8; 12] = rand::random();
    let pick: String = bytes.iter().map(|b| PLAIN[usize::from(b % 32)] as char).collect();
    format!("{}-{}-{}", &pick[..4], &pick[4..8], &pick[8..])
}

async fn new_code(tx: &mut PgConnection, id: Uuid) -> Result<PairCode> {
    let (code, expires_at) = (pair_code(), Utc::now() + Duration::minutes(15));
    sqlx::query("UPDATE access.machine SET pair_hash = $2, pair_expires_at = $3, version = version + 1 WHERE id = $1")
        .bind(id)
        .bind(auth::hash(&code))
        .bind(expires_at)
        .execute(tx)
        .await?;
    Ok(PairCode { machine_id: id, code: Some(Secret(code)), expires_at })
}

/// Add a machine. The answer has a code that pairs it once, within 15 minutes. Only a person can do this.
#[utoipa::path(post, path = "/v1/access/machines", operation_id = "addMachine", tag = "Access", request_body = NewMachine,
    responses((status = 201, body = PairCode), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewMachine>) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    if body.name.trim().is_empty() {
        return Err(Error::invalid("name", "Enter a name your staff will recognize."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/access/machines");
    let tx = &mut change.tx;
    let point: Option<(Uuid,)> =
        sqlx::query_as("SELECT club_id FROM access.point WHERE id = $1 AND closed_at IS NULL FOR UPDATE").bind(body.point_id).fetch_optional(&mut **tx).await?;
    let no_point = || Error::invalid("point_id", "Choose the desk or door it is connected to.");
    let (club,) = point.ok_or_else(no_point)?;
    caller.need_at("access.manage", club).map_err(|_| no_point())?;
    let kind: Option<(String,)> = sqlx::query_as("SELECT code FROM access.machine_kind WHERE code = $1").bind(&body.kind).fetch_optional(&mut **tx).await?;
    kind.ok_or_else(|| Error::invalid("kind", "That is not a kind of machine."))?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO access.machine (id, club_id, point_id, name, kind) VALUES ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(club)
        .bind(body.point_id)
        .bind(body.name.trim())
        .bind(&body.kind)
        .execute(&mut **tx)
        .await?;
    let code = new_code(tx, id).await?;
    let actor = caller.actor();
    audit(tx, &actor, "machine.added", ("machine", id), None, None, Some(json!({ "name": body.name.trim(), "kind": body.kind, "club_id": club }))).await?;
    event(tx, &actor, "machine.added", ("machine", id), 1, json!({ "club_id": club })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &code)?).await
}

/// A new code for a machine, for the first time or for a new computer in its place. The old computer keeps working until the new one is paired. Only a person can do this.
#[utoipa::path(post, path = "/v1/access/machines/{id}/code", operation_id = "makePairCode", tag = "Access", params(("id" = Uuid, Path)),
    responses((status = 201, body = PairCode), (status = 409, body = Problem)))]
pub async fn code(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/access/machines/{id}/code"));
    let tx = &mut change.tx;
    let had = machine(tx, id).await?;
    caller.need_of("access.manage", had.club_id, "machine")?;
    if had.switched_off_at.is_some() {
        return Err(Error::conflict("This machine is switched off. Add a new one."));
    }
    let code = new_code(tx, id).await?;
    let actor = caller.actor();
    audit(tx, &actor, "machine.code_made", ("machine", id), None, None, Some(json!({ "name": had.name, "club_id": had.club_id }))).await?;
    event(tx, &actor, "machine.code_made", ("machine", id), 2, json!({ "club_id": had.club_id })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &code)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SwitchOff {
    /// Such as "Stolen" or "Replaced".
    pub reason: String,
}

/// Switch a machine off for good. Its key stops working at once. Only a person can do this.
#[utoipa::path(post, path = "/v1/access/machines/{id}/switch-off", operation_id = "switchOffMachine", tag = "Access", params(("id" = Uuid, Path)), request_body = SwitchOff,
    responses((status = 200, body = Machine), (status = 409, body = Problem)))]
pub async fn switch_off(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SwitchOff>) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    let why = body.reason.trim();
    if why.is_empty() {
        return Err(Error::invalid("reason", "Give a reason, such as lost."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/access/machines/{id}/switch-off"));
    let tx = &mut change.tx;
    let had = machine(tx, id).await?;
    caller.need_of("access.manage", had.club_id, "machine")?;
    let done = sqlx::query(
        "UPDATE access.machine SET switched_off_at = now(), switched_off_why = $2, key_hash = NULL, pair_hash = NULL, pair_expires_at = NULL, version = version + 1
         WHERE id = $1 AND switched_off_at IS NULL",
    )
    .bind(id)
    .bind(why)
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::conflict("This machine is already switched off."));
    }
    let actor = caller.actor();
    audit(tx, &actor, "machine.switched_off", ("machine", id), None, None, Some(json!({ "name": had.name, "reason": why, "club_id": had.club_id }))).await?;
    event(tx, &actor, "machine.switched_off", ("machine", id), 1_000_000, json!({ "club_id": had.club_id })).await?;
    let now = machine(tx, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}

/// A machine has no sign in, so it is told in its own words that it has to be paired again.
fn switched_off() -> Error {
    Error::Told(Box::new(Problem {
        kind: "switched_off".into(),
        status: 401,
        detail: "Harbor doesn't recognize this machine, or it was switched off. Pair it again.".into(),
        field: None,
        blocked_by: None,
    }))
}

fn code_used() -> Error {
    Error::Told(Box::new(Problem {
        kind: "code_used".into(),
        status: 401,
        detail: "This code has already been used or has expired. Create a new one in Harbor.".into(),
        field: None,
        blocked_by: None,
    }))
}

/// A paired machine that is calling with its own key.
pub struct AtMachine {
    id: Uuid,
    name: String,
    club: Club,
    point: Uuid,
    place: String,
}

impl FromRequestParts<App> for AtMachine {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let key = parts.headers.get("x-harbor-machine").and_then(|v| v.to_str().ok()).ok_or_else(switched_off)?;
        let row: Option<(Uuid, String, Uuid, Uuid, String)> = sqlx::query_as(
            "UPDATE access.machine SET last_seen_at = now() WHERE key_hash = $1 AND switched_off_at IS NULL RETURNING id, name, club_id, point_id,
               (SELECT coalesce(p.id_there, '') FROM access.point p WHERE p.id = point_id)",
        )
        .bind(auth::hash(key))
        .fetch_optional(&app.pool)
        .await?;
        let (id, name, club, point, place) = row.ok_or_else(switched_off)?;
        let club = Club::read(&mut *app.pool.acquire().await?, club).await?;
        Ok(Self { id, name, club, point, place })
    }
}

/// The code a machine is paired with, sent in a header so that it is in no log.
pub struct Code(String);

impl FromRequestParts<App> for Code {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self> {
        let code = parts.headers.get("x-harbor-pair").and_then(|v| v.to_str().ok()).ok_or_else(code_used)?;
        let plain: String = code.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
        if plain.len() != 12 {
            return Err(code_used());
        }
        Ok(Self(auth::hash(&format!("{}-{}-{}", &plain[..4], &plain[4..8], &plain[8..]))))
    }
}

/// Pair a machine with the code from the back office. The code works once.
#[utoipa::path(post, path = "/v1/machine/pair", operation_id = "pairMachine", tag = "Machines", params(("X-Harbor-Pair" = String, Header)),
    responses((status = 200, body = Paired), (status = 401, body = Problem)))]
pub async fn pair(State(app): State<App>, code: Code) -> Result<Json<Paired>> {
    let key = format!("hbm_{}", auth::secret());
    let mut tx = app.pool.begin().await?;
    let row: Option<(Uuid, String, Uuid, i64)> = sqlx::query_as(
        "UPDATE access.machine SET key_hash = $2, pair_hash = NULL, pair_expires_at = NULL, list_at = NULL, list_until = NULL, paired_at = now(), last_seen_at = now(), version = version + 1
         WHERE pair_hash = $1 AND pair_expires_at > now() AND switched_off_at IS NULL RETURNING id, name, club_id, last_sequence",
    )
    .bind(&code.0)
    .bind(auth::hash(&key))
    .fetch_optional(&mut *tx)
    .await?;
    let (id, name, club, sequence) = row.ok_or_else(code_used)?;
    let club = Club::read(&mut tx, club).await?;
    let public_key = hex::encode(signing(&mut tx).await?.pair.public_key().as_ref());
    let actor = json!({ "kind": "machine", "id": id, "name": name });
    audit(&mut tx, &actor, "machine.paired", ("machine", id), None, None, Some(json!({ "club_id": club.id }))).await?;
    event(&mut tx, &actor, "machine.paired", ("machine", id), 3, json!({ "club_id": club.id })).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(Paired { machine_id: id, name, club_id: club.id, club: club.name, key, public_key, sequence }))
}

/// Ask whether to open for what was scanned. Nothing is written down: the machine sends the entry after.
#[utoipa::path(post, path = "/v1/machine/check", operation_id = "machineCheck", tag = "Machines", params(("X-Harbor-Machine" = String, Header)), request_body = MachineCheck,
    responses((status = 200, body = MachineAnswer), (status = 401, body = Problem)))]
pub async fn check(State(app): State<App>, at: AtMachine, Json(body): Json<MachineCheck>) -> Result<Json<MachineAnswer>> {
    if body.text.len() > 400 {
        return Err(Error::invalid("text", "Scan again."));
    }
    let mut asked = door::scan(&app, &at.club, door::At { reader: at.point, place: &at.place, gate: true }, &body.text).await?;
    let (mut db, now) = (app.pool.acquire().await?, Utc::now());
    let first = match asked.found.take() {
        Some(found) => Some(found),
        None => who(&mut db, &body.text, at.club.id, Some(at.point), now).await?,
    };
    // The reader of a door sends a number whole or not at all, so a number that is somebody's card is that card.
    let found = match first {
        Some(found) => found,
        None => {
            // Only a club that said how long its cards are can know that one was cut short.
            let sure = rule(&mut db, at.club.id).await?.card_lengths.is_empty();
            read(&mut db, None, &body.text, at.club.id, sure).await?
        }
    };
    let mut answer = match found {
        Found::Person(person, _) => {
            let own = may_enter(&mut db, person, at.club.id, now).await?;
            let words = own.words.clone();
            let mut decision = asked.or(own);
            // The reason tells the entry log how they came in. Whoever stands at the door reads their plan, as always.
            if decision.reason == door::WITHOUT_ANSWER {
                decision.words = words;
            }
            MachineAnswer { person_id: Some(person), decision }
        }
        Found::No(None, decision) => MachineAnswer { person_id: None, decision: asked.or_nobody(decision) },
        Found::No(person_id, decision) => MachineAnswer { person_id, decision },
        Found::Guest(_) => MachineAnswer { person_id: None, decision: EntryDecision::no("guest", "Guests, please check in at the front desk.") },
    };
    // A door does not say which numbers are nearly right.
    if answer.person_id.is_none() && ["unknown", "not_read"].contains(&answer.decision.reason.as_str()) {
        answer.decision.words = "Please scan your card again, or go to the front desk.".into();
    }
    // Anybody near a door can read what it shows, so the reason for a block and the words of another system stay with the staff.
    if matches!(answer.decision.reason.as_str(), "blocked" | "refused_there" | "ask_desk" | "copy_old" | "not_here_yet" | "two_people") {
        answer.decision.words = "Please see the front desk.".into();
    }
    Ok(Json(answer))
}

/// Send what happened at a machine, in the order it happened. What was taken before is not taken twice.
#[utoipa::path(post, path = "/v1/machine/entries", operation_id = "sendMachineEntries", tag = "Machines", params(("X-Harbor-Machine" = String, Header)), request_body = Vec<MachineEntry>,
    responses((status = 200, body = EntriesTaken), (status = 401, body = Problem), (status = 409, body = Problem)))]
pub async fn entries(State(app): State<App>, at: AtMachine, Json(body): Json<Vec<MachineEntry>>) -> Result<Json<EntriesTaken>> {
    if body.len() > 500 {
        return Err(Error::invalid("entries", "Send at most 500 at a time."));
    }
    let mut tx = app.pool.begin().await?;
    // The lock makes two copies of one batch wait for each other.
    let (mut last,): (i64,) = sqlx::query_as("SELECT last_sequence FROM access.machine WHERE id = $1 FOR UPDATE").bind(at.id).fetch_one(&mut *tx).await?;
    let (actor, mut visits) = (json!({ "kind": "machine", "id": at.id, "name": at.name }), Vec::new());
    for mut e in body {
        if e.sequence <= last {
            continue;
        }
        if e.sequence != last + 1 {
            return Err(Error::conflict(format!("Entry {} is missing. Send from there.", last + 1)));
        }
        let how = if e.how == "code" { "code" } else { "card" };
        // A door without its link goes by its list, and that is Harbor's data too.
        let mut by_data = None;
        if let Some(person) = e.person_id.filter(|_| e.let_in && (e.offline || e.reason == door::WITHOUT_ANSWER))
            && let Ok(person) = crate::people::now(&mut tx, person).await
            && let Some((as_of, words)) =
                door::let_in_by_data(&mut tx, door::AtGate { club: &at.club, person, place: &at.place, at: e.happened_at.min(Utc::now()), offline: e.offline })
                    .await?
        {
            (e.reason, e.words) = (door::WITHOUT_ANSWER.into(), words);
            by_data = Some((person, as_of));
        }
        sqlx::query(
            "INSERT INTO access.entry (id, club_id, point_id, machine_id, sequence, person_id, let_in, how, reason, words, offline, actor, happened_at)
             VALUES ($1, $2, $3, $4, $5, (SELECT id FROM people.person WHERE id = $6), $7, $8, $9, $10, $11, $12, least($13, now()))",
        )
        .bind(e.id)
        .bind(at.club.id)
        .bind(at.point)
        .bind(at.id)
        .bind(e.sequence)
        .bind(e.person_id)
        .bind(e.let_in)
        .bind(how)
        .bind(e.reason.chars().take(50).collect::<String>())
        .bind(e.words.chars().take(300).collect::<String>())
        .bind(e.offline)
        .bind(&actor)
        .bind(e.happened_at)
        .execute(&mut *tx)
        .await?;
        if let Some((person, as_of)) = by_data {
            door::note_without_answer(&mut tx, &actor, e.id, at.club.id, Some(person), as_of).await?;
        }
        let kind = if e.let_in { "entry.let_in" } else { "entry.refused" };
        event(&mut tx, &actor, kind, ("entry", e.id), 1, json!({ "club_id": at.club.id, "person_id": e.person_id, "reason": e.reason })).await?;
        // A machine may name somebody who is no longer here.
        if let Some(person) = e.person_id.filter(|_| e.let_in)
            && let Ok(person) = crate::people::now(&mut tx, person).await
        {
            let visit = Visit { entry: e.id, club: at.club.id, person, place: &at.place, at: e.happened_at.min(Utc::now()) };
            visits.extend(door::came_in(&mut tx, &actor, visit).await?);
        }
        last = e.sequence;
    }
    sqlx::query("UPDATE access.machine SET last_sequence = $2 WHERE id = $1").bind(at.id).bind(last).execute(&mut *tx).await?;
    tx.commit().await?;
    app.publish().await;
    // After a long time without a link there are many. The rest goes one after the other.
    for id in visits.into_iter().take(5) {
        command::soon(&app, id).await?;
    }
    Ok(Json(EntriesTaken { sequence: last }))
}

/// Everyone this club's doors may open for without asking, signed. It holds no names and no card numbers.
#[utoipa::path(get, path = "/v1/machine/allow-list", operation_id = "readAllowList", tag = "Machines", params(("X-Harbor-Machine" = String, Header)),
    responses((status = 200, body = SignedList), (status = 401, body = Problem)))]
pub async fn allow_list(State(app): State<App>, at: AtMachine) -> Result<Json<SignedList>> {
    let mut db = app.pool.acquire().await?;
    let now = Utc::now();
    let rule = rule(&mut db, at.club.id).await?;
    // Where another system decides, the list is a copy, and good for no longer than a copy is.
    let mut good_until = now + Duration::hours(rule.list_hours().into());
    if let Some(end) = door::copy_ends(&mut db, at.club.id, &at.place).await? {
        good_until = good_until.min(end);
    }
    let mut classes: std::collections::HashMap<Uuid, Vec<Place>> = Default::default();
    for (person, place) in places(&mut db, &at.club, None, now, good_until + Duration::minutes(Place::EARLY_MINUTES)).await? {
        classes.entry(person).or_default().push(place);
    }
    let mut people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT mp.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
         WHERE m.state <> 'ended' AND (m.club_id = $1 OR m.plan_id IN (SELECT plan_id FROM access.plan_access WHERE every_club))",
    )
    .bind(at.club.id)
    .fetch_all(&mut *db)
    .await?;
    let members: std::collections::HashSet<Uuid> = people.iter().copied().collect();
    people.extend(classes.keys().filter(|p| !members.contains(p)));
    let facts = facts(&mut db, &at.club, &people, now).await?;
    let cards: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT person_id, value FROM access.entry_credential WHERE ended_at IS NULL AND person_id = ANY($1)
         UNION SELECT r.person_id, r.value FROM people.person_external_ref r WHERE r.person_id = ANY($1) AND r.system IN (SELECT system FROM access.card_system)
           AND access.ended_there(r.id, r.person_id) IS NULL AND NOT EXISTS (SELECT 1 FROM access.entry_credential c WHERE lower(c.value) = lower(r.value))",
    )
    .bind(&people)
    .fetch_all(&mut *db)
    .await?;
    let salt = auth::secret();
    let mut prints: std::collections::HashMap<Uuid, Vec<String>> = Default::default();
    for (person, value) in cards {
        prints.entry(person).or_default().push(rules::card_print(&salt, &value));
    }
    let mut phones: std::collections::HashMap<Uuid, Vec<Phone>> = Default::default();
    for (person, phone) in pass::phones(&mut db, at.club.id, &people, good_until).await? {
        phones.entry(person).or_default().push(phone);
    }
    // Someone who must first speak to the desk is left off. So a door without its link sends them there.
    let mut listed: Vec<Listed> = facts
        .into_iter()
        .filter(|(_, f)| !f.closed && f.blocked.is_none() && f.owes.is_none() && f.unsigned.is_empty())
        .map(|(id, f)| Listed {
            id,
            cards: prints.remove(&id).unwrap_or_default(),
            phones: phones.remove(&id).unwrap_or_default(),
            holds: f.holds.into_iter().filter(|h| !h.hours.is_empty()).collect(),
            places: classes.remove(&id).unwrap_or_default(),
        })
        .filter(|l| !l.holds.is_empty() || !l.places.is_empty())
        .collect();
    listed.sort_by_key(|l| l.id);
    sqlx::query("UPDATE access.machine SET list_at = $2, list_until = $3 WHERE id = $1").bind(at.id).bind(now).bind(good_until).execute(&mut *db).await?;
    let list = AllowList {
        club: at.club.id,
        time_zone: at.club.time_zone,
        issued_at: now,
        good_until,
        code_seconds: rule.code_seconds.into(),
        wait_ms: door::may_take(&mut db, at.club.id).await?,
        salt,
        people: listed,
    };
    Ok(Json(rules::sign_list(&signing(&mut db).await?.pair, &list)?))
}

/// Say how a machine and its scanners and doors are doing.
#[utoipa::path(post, path = "/v1/machine/report", operation_id = "sendMachineReport", tag = "Machines", params(("X-Harbor-Machine" = String, Header)), request_body = MachineReport,
    responses((status = 204), (status = 401, body = Problem)))]
pub async fn report(State(app): State<App>, at: AtMachine, Json(body): Json<MachineReport>) -> Result<StatusCode> {
    if body.devices.len() > 50 || body.program_version.len() > 100 || body.platform.len() > 200 {
        return Err(Error::invalid("devices", "This is more than one machine has."));
    }
    let now = serde_json::to_value(&body.devices)?;
    let mut tx = app.pool.begin().await?;
    let had: (Value,) = sqlx::query_as("SELECT devices FROM access.machine WHERE id = $1 FOR UPDATE").bind(at.id).fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE access.machine SET program_version = $2, platform = $3, devices = $4 WHERE id = $1")
        .bind(at.id)
        .bind(&body.program_version)
        .bind(&body.platform)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    // Only a change is news, such as a door that stopped answering.
    if had.0 != now {
        let actor = json!({ "kind": "machine", "id": at.id, "name": at.name });
        let broken: Vec<&str> = body.devices.iter().filter(|d| !d.working).map(|d| d.name.as_str()).collect();
        event(&mut tx, &actor, "machine.devices_changed", ("machine", at.id), 4, json!({ "club_id": at.club.id, "not_working": broken })).await?;
    }
    tx.commit().await?;
    app.publish().await;
    Ok(StatusCode::NO_CONTENT)
}
