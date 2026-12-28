//! Desk computers, doors and gates: paired once, held to one club, and switched off when lost.

use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, Utc};
use harbor_core::access::{
    self as rules, AllowList, Device, EntriesTaken, EntryDecision, Listed, MachineAnswer, MachineCheck, MachineEntry, MachineReport, Paired, Place, SignedList,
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
    /// `desk`, `door`, `gate` or `screen`.
    pub kind: String,
    pub kind_name: String,
    pub program_version: Option<String>,
    pub platform: Option<String>,
    #[sqlx(json)]
    pub devices: Vec<Device>,
    pub paired_at: Option<DateTime<Utc>>,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// `waiting` to be paired, `connected`, `quiet` or `off`.
    #[sqlx(default)]
    pub state: String,
    pub switched_off_at: Option<DateTime<Utc>>,
    pub switched_off_why: Option<String>,
    /// A pairing code is out and still works.
    pub pair_until: Option<DateTime<Utc>>,
}
const MACHINE: &str = "SELECT m.id, m.club_id, c.name AS club, m.point_id, p.name AS point, m.name, m.kind, k.name AS kind_name, m.program_version, m.platform, m.devices, m.paired_at,
    m.last_seen_at, m.switched_off_at, m.switched_off_why, CASE WHEN m.pair_expires_at > now() THEN m.pair_expires_at END AS pair_until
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

/// How many machines a club has in use, and what of them does not work. A screen at the entrance is not among them, since the desk lets people in
/// without it. What belongs to a quiet machine is not told apart.
pub async fn not_working(db: &mut PgConnection, club: Uuid) -> Result<(i64, Vec<NotWorking>)> {
    let sql = format!(
        "{MACHINE} WHERE m.club_id = $1 AND m.paired_at IS NOT NULL AND m.switched_off_at IS NULL AND m.kind <> 'screen' ORDER BY m.last_seen_at, m.id"
    );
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
    /// `desk`, `door`, `gate`, or `screen` for one that shows whether somebody may come in and can do nothing else.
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
        return Err(Error::invalid("name", "Give it a name staff will know."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/access/machines");
    let tx = &mut change.tx;
    let point: Option<(Uuid,)> =
        sqlx::query_as("SELECT club_id FROM access.point WHERE id = $1 AND closed_at IS NULL FOR UPDATE").bind(body.point_id).fetch_optional(&mut **tx).await?;
    let no_point = || Error::invalid("point_id", "Choose the desk or door it stands at.");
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
        "UPDATE access.machine SET switched_off_at = now(), switched_off_why = $2, key_hash = NULL, screen_key_hash = NULL, pair_hash = NULL, pair_expires_at = NULL, version = version + 1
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
        detail: "Harbor does not know this machine, or it was switched off. Pair it again.".into(),
        field: None,
    }))
}

fn code_used() -> Error {
    Error::Told(Box::new(Problem {
        kind: "code_used".into(),
        status: 401,
        detail: "This code has already been used or has expired. Create a new one in Harbor.".into(),
        field: None,
    }))
}

/// A paired machine that is calling with its own key.
pub struct AtMachine {
    pub id: Uuid,
    pub name: String,
    pub club: Club,
    pub point: Uuid,
}

/// A screen at the entrance that is calling with its own key, which opens nothing that takes an `AtMachine`.
pub struct AtEntrance(pub AtMachine);

async fn calling(parts: &Parts, app: &App, by_key: &'static str) -> Result<AtMachine> {
    let key = parts.headers.get("x-harbor-machine").and_then(|v| v.to_str().ok()).ok_or_else(switched_off)?;
    let row: Option<(Uuid, String, Uuid, Uuid)> = sqlx::query_as(by_key).bind(auth::hash(key)).fetch_optional(&app.pool).await?;
    let (id, name, club, point) = row.ok_or_else(switched_off)?;
    let club = Club::read(&mut *app.pool.acquire().await?, club).await?;
    Ok(AtMachine { id, name, club, point })
}

impl FromRequestParts<App> for AtMachine {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        calling(
            parts,
            app,
            "UPDATE access.machine SET last_seen_at = now() WHERE key_hash = $1 AND switched_off_at IS NULL RETURNING id, name, club_id, point_id",
        )
        .await
    }
}

impl FromRequestParts<App> for AtEntrance {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let by_key =
            "UPDATE access.machine SET last_seen_at = now() WHERE screen_key_hash = $1 AND switched_off_at IS NULL RETURNING id, name, club_id, point_id";
        calling(parts, app, by_key).await.map(Self)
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

/// Takes a code once and keeps the hash of a new key. A code for a screen makes a screen and nothing else, and the other way round.
async fn take_code(tx: &mut PgConnection, code: &Code, key: &str, for_screen: bool) -> Result<(Uuid, Club, String, i64)> {
    let sql = if for_screen {
        "UPDATE access.machine SET screen_key_hash = $2, pair_hash = NULL, pair_expires_at = NULL, paired_at = now(), last_seen_at = now(), version = version + 1
         WHERE pair_hash = $1 AND pair_expires_at > now() AND switched_off_at IS NULL AND kind = 'screen' RETURNING id, name, club_id, last_sequence"
    } else {
        "UPDATE access.machine SET key_hash = $2, pair_hash = NULL, pair_expires_at = NULL, paired_at = now(), last_seen_at = now(), version = version + 1
         WHERE pair_hash = $1 AND pair_expires_at > now() AND switched_off_at IS NULL AND kind <> 'screen' RETURNING id, name, club_id, last_sequence"
    };
    let row: Option<(Uuid, String, Uuid, i64)> = sqlx::query_as(sql).bind(&code.0).bind(auth::hash(key)).fetch_optional(&mut *tx).await?;
    let (id, name, club, sequence) = row.ok_or_else(code_used)?;
    let club = Club::read(tx, club).await?;
    let actor = json!({ "kind": "machine", "id": id, "name": name });
    audit(tx, &actor, "machine.paired", ("machine", id), None, None, Some(json!({ "club_id": club.id }))).await?;
    event(tx, &actor, "machine.paired", ("machine", id), 3, json!({ "club_id": club.id })).await?;
    Ok((id, club, name, sequence))
}

/// Pair a machine with the code from the back office. The code works once.
#[utoipa::path(post, path = "/v1/machine/pair", operation_id = "pairMachine", tag = "Machines", params(("X-Harbor-Pair" = String, Header)),
    responses((status = 200, body = Paired), (status = 401, body = Problem)))]
pub async fn pair(State(app): State<App>, code: Code) -> Result<Json<Paired>> {
    let key = format!("hbm_{}", auth::secret());
    let mut tx = app.pool.begin().await?;
    let (id, club, name, sequence) = take_code(&mut tx, &code, &key, false).await?;
    let public_key = hex::encode(signing(&mut tx).await?.pair.public_key().as_ref());
    tx.commit().await?;
    app.publish().await;
    Ok(Json(Paired { machine_id: id, name, club_id: club.id, club: club.name, key, public_key, sequence }))
}

/// What a screen at the entrance is given once, when it is paired.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct PairedScreen {
    pub machine_id: Uuid,
    pub name: String,
    pub club: String,
    pub time_zone: String,
    /// Its own key. It sends a scan at this club and does nothing else.
    pub key: String,
    /// How many letters and digits a card of this club has, when the club said so.
    pub card_lengths: Vec<i32>,
}

/// Pair a screen at the entrance with the code from the back office. The code works once.
#[utoipa::path(post, path = "/v1/machine/screen/pair", operation_id = "pairScreen", tag = "Machines", params(("X-Harbor-Pair" = String, Header)),
    responses((status = 200, body = PairedScreen), (status = 401, body = Problem)))]
pub async fn pair_screen(State(app): State<App>, code: Code) -> Result<Json<PairedScreen>> {
    let key = format!("hbs_{}", auth::secret());
    let mut tx = app.pool.begin().await?;
    let (id, club, name, _) = take_code(&mut tx, &code, &key, true).await?;
    let card_lengths = rule(&mut tx, club.id).await?.card_lengths;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(PairedScreen { machine_id: id, name, club: club.name, time_zone: club.time_zone, key, card_lengths }))
}

/// Ask whether to open for what was scanned. Nothing is written down: the machine sends the entry after.
#[utoipa::path(post, path = "/v1/machine/check", operation_id = "machineCheck", tag = "Machines", params(("X-Harbor-Machine" = String, Header)), request_body = MachineCheck,
    responses((status = 200, body = MachineAnswer), (status = 401, body = Problem)))]
pub async fn check(State(app): State<App>, at: AtMachine, Json(body): Json<MachineCheck>) -> Result<Json<MachineAnswer>> {
    let (mut db, now) = (app.pool.acquire().await?, Utc::now());
    if body.text.len() > 400 {
        return Err(Error::invalid("text", "Scan again."));
    }
    // The reader of a door sends a number whole or not at all, so a number that is somebody's card is that card.
    let found = match who(&mut db, &body.text, at.club.id, now).await? {
        Some(found) => found,
        None => {
            // Only a club that said how long its cards are can know that one was cut short.
            let sure = rule(&mut db, at.club.id).await?.card_lengths.is_empty();
            read(&mut db, &body.text, at.club.id, now, sure).await?
        }
    };
    let mut answer = match found {
        Found::Person(person, _) => MachineAnswer { person_id: Some(person), decision: may_enter(&mut db, person, at.club.id, now).await? },
        Found::No(person_id, decision) => MachineAnswer { person_id, decision },
        Found::Guest(_) => MachineAnswer { person_id: None, decision: EntryDecision::no("guest", "Guests come in at the desk.") },
    };
    // A door does not say which numbers are nearly right.
    if answer.person_id.is_none() && ["unknown", "not_read"].contains(&answer.decision.reason.as_str()) {
        answer.decision.words = "This card was not read. Scan it again, or ask at the front desk.".into();
    }
    // Anybody near a door can read what it shows, so the reason for a block stays with the staff.
    if answer.decision.reason == "blocked" {
        answer.decision.words = "Please ask at the front desk.".into();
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
    let actor = json!({ "kind": "machine", "id": at.id, "name": at.name });
    for e in body {
        if e.sequence <= last {
            continue;
        }
        if e.sequence != last + 1 {
            return Err(Error::conflict(format!("Entry {} is missing. Send from there.", last + 1)));
        }
        let how = if e.how == "code" { "code" } else { "card" };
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
        let kind = if e.let_in { "entry.let_in" } else { "entry.refused" };
        event(&mut tx, &actor, kind, ("entry", e.id), 1, json!({ "club_id": at.club.id, "person_id": e.person_id, "reason": e.reason })).await?;
        last = e.sequence;
    }
    sqlx::query("UPDATE access.machine SET last_sequence = $2 WHERE id = $1").bind(at.id).bind(last).execute(&mut *tx).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(EntriesTaken { sequence: last }))
}

/// Everyone this club's doors may open for without asking, signed. It holds no names and no card numbers.
#[utoipa::path(get, path = "/v1/machine/allow-list", operation_id = "readAllowList", tag = "Machines", params(("X-Harbor-Machine" = String, Header)),
    responses((status = 200, body = SignedList), (status = 401, body = Problem)))]
pub async fn allow_list(State(app): State<App>, at: AtMachine) -> Result<Json<SignedList>> {
    let mut db = app.pool.acquire().await?;
    let now = Utc::now();
    let rule = rule(&mut db, at.club.id).await?;
    let good_until = now + Duration::hours(rule.allow_list_hours.into());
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
           AND NOT EXISTS (SELECT 1 FROM access.entry_credential c WHERE lower(c.value) = lower(r.value))",
    )
    .bind(&people)
    .fetch_all(&mut *db)
    .await?;
    let salt = auth::secret();
    let mut prints: std::collections::HashMap<Uuid, Vec<String>> = Default::default();
    for (person, value) in cards {
        prints.entry(person).or_default().push(rules::card_print(&salt, &value));
    }
    // Someone who must first speak to the desk is left off. So a door without its link sends them there.
    let mut listed: Vec<Listed> = facts
        .into_iter()
        .filter(|(_, f)| !f.closed && f.blocked.is_none() && f.owes.is_none() && f.unsigned.is_empty())
        .map(|(id, f)| Listed {
            id,
            cards: prints.remove(&id).unwrap_or_default(),
            holds: f.holds.into_iter().filter(|h| !h.hours.is_empty()).collect(),
            places: classes.remove(&id).unwrap_or_default(),
        })
        .filter(|l| !l.holds.is_empty() || !l.places.is_empty())
        .collect();
    listed.sort_by_key(|l| l.id);
    let list =
        AllowList { club: at.club.id, time_zone: at.club.time_zone, issued_at: now, good_until, code_seconds: rule.code_seconds.into(), salt, people: listed };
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
