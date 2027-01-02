//! Who runs what: a club's current system, which Harbor follows, or Harbor. The database refuses a
//! write in the wrong place. This says it in words beforehand, and tells an import what to leave alone.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Utc};
use harbor_core::check::{Checked, Row};
use harbor_core::format::HARBOR_SOURCE;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::choose::{self, Chosen};
use super::classes;
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

pub const AREAS: &[(&str, &str)] = &[
    ("people", "People"),
    ("memberships", "Memberships"),
    ("payments", "Payments"),
    ("classes", "Classes and bookings"),
    ("documents", "Documents"),
    ("access", "Entry and cards"),
];

pub fn area_name(area: &str) -> &'static str {
    AREAS.iter().find(|a| a.0 == area).map_or("This", |a| a.1)
}

fn there(area: &str) -> Error {
    Error::run_there(format!(
        "{} at this club are still run by your current system. Make the change there, and it shows here after the next update.",
        area_name(area)
    ))
}

/// Refuses a change to something the current system still runs. Every write of a club's own data asks this.
pub async fn may_write(db: &mut PgConnection, club: Uuid, area: &str, person: Option<Uuid>, activity: Option<Uuid>) -> Result<()> {
    let runner: Option<String> =
        sqlx::query_scalar("SELECT platform.runner($1, $2, $3, $4)").bind(club).bind(area).bind(person).bind(activity).fetch_one(db).await?;
    if runner.as_deref() == Some("there") { Err(there(area)) } else { Ok(()) }
}

/// Refuses a switch while something about money of this payer has no certain end.
pub fn money_open(payer: &str) -> Error {
    Error::conflict(format!(
        "A payment or membership request for {payer} has no confirmed result in the current system, or a membership still has to be ended there. Nothing was switched. Check it there and record the result."
    ))
}

/// Refuses money in the hand for what the current system bills. `open` when nobody knows how its last charge ended.
pub fn taken_there(open: bool) -> Error {
    let words = if open {
        "Their last payment in the previous system has no confirmed result, so this could be paid twice. Record the result under Move data first."
    } else {
        "Take this payment in your current system. It bills this person, and would charge the same amount again."
    };
    Error::because(409, "not_possible_there", words)
}

/// The words for what the database refused, when it was about who runs it.
pub fn refused(e: &sqlx::Error) -> Option<Error> {
    let e = e.as_database_error()?;
    let area = e.try_downcast_ref::<sqlx::postgres::PgDatabaseError>().and_then(|e| e.detail()).unwrap_or_default().to_string();
    match e.code()?.as_ref() {
        "HB012" => Some(there(&area)),
        "HB013" => Some(Error::conflict(format!("{} at this club are run by Harbor now, so an import cannot change them.", area_name(&area)))),
        "HB014" => Some(Error::conflict("Your current system may still bill this payer. Confirm first, under Move data, that it no longer does.")),
        "HB020" => Some(taken_there(area == "open")),
        "HB016" => {
            let some = if area == "1" { "One request has" } else { "Some requests have" };
            Some(Error::conflict(format!("{some} no confirmed result in the current system yet. Nothing was switched. Try again when no request is open.")))
        }
        "HB019" => Some(money_open(&area)),
        "HB018" => Some(there(&area)),
        "HB027" => Some(Error::conflict(
            "An import could not bring a credit of this payer, and nobody has decided about it yet. Open the last import under Move data.",
        )),
        "HB015" => Some(Error::conflict(crate::imports::HALF_WRITTEN)),
        _ => None,
    }
}

/// Whether an import may write a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stand {
    Take,
    /// The club waits for its last import.
    Frozen,
    /// Harbor runs it.
    Here,
    NotChosen,
}

/// What an import has to leave alone. Rows that are not listed may be written.
#[derive(Default)]
pub struct Reach {
    rows: HashMap<&'static str, HashMap<String, Stand>>,
    /// Ways to pay at clubs that never had another system.
    ways: HashSet<String>,
}

impl Reach {
    pub fn of(&self, file: &str, id: &str) -> Stand {
        self.rows.get(file).and_then(|f| f.get(id)).copied().unwrap_or(Stand::Take)
    }
    /// Whether this way to pay is Harbor's at a club without a move, which has no list of what came for it.
    pub fn always_ours(&self, id: &str) -> bool {
        self.ways.contains(id)
    }

    /// A row that says again what another one says.
    pub fn leave_out(&mut self, file: &'static str, id: String) {
        self.rows.entry(file).or_default().insert(id, Stand::NotChosen);
    }
}

/// Which area the rows of a file belong to.
pub fn area_of(file: &str) -> &'static str {
    match file {
        "memberships" | "membership_people" | "freezes" | "price_changes" => "memberships",
        "payment_methods" | "balances" | "invoices" | "payments" => "payments",
        file if classes::kind(file).is_some() => "classes",
        _ => "people",
    }
}

/// The ids here of everything loaded from a source, for one file.
pub async fn ids(db: &mut PgConnection, source: &str, file: &str) -> Result<HashMap<String, Uuid>> {
    Ok(sqlx::query_as::<_, (String, Uuid)>("SELECT source_key, target_id FROM platform.import_record WHERE source = $1 AND file = $2")
        .bind(source)
        .bind(file)
        .fetch_all(db)
        .await?
        .into_iter()
        .collect())
}

struct Known {
    clubs: HashMap<String, Uuid>,
    people: HashMap<String, Uuid>,
    memberships: HashMap<String, Uuid>,
    /// Who runs each area of a club, and whether it is frozen.
    runs: HashMap<(Uuid, String), Stand>,
    classes: Classes,
    /// People run by Harbor before their club, and for which club.
    here: HashSet<(Uuid, Uuid)>,
    /// Home club and other clubs of people already in Harbor.
    homes: HashMap<Uuid, (Option<Uuid>, Vec<Uuid>)>,
    /// Club and payer of memberships already in Harbor.
    held: HashMap<Uuid, (Uuid, Option<Uuid>)>,
    /// Club and payer of ways to pay already in Harbor.
    ways: HashMap<String, (Uuid, Option<Uuid>)>,
    /// Clubs that never had another system and have ways to pay.
    ours: HashSet<Uuid>,
}

/// Where a class belongs, from Harbor and by the current system's ids.
#[derive(Default)]
struct Classes {
    /// Types of class that are run apart from their club.
    apart: HashMap<(Uuid, Uuid), Stand>,
    types: HashMap<String, Uuid>,
    sessions: HashMap<String, (Uuid, Uuid)>,
}

impl Classes {
    async fn read(db: &mut PgConnection, source: &str) -> Result<Self> {
        let apart: Vec<(Uuid, Uuid, bool)> =
            sqlx::query_as("SELECT club_id, activity_id, runner = 'here' FROM platform.run_by WHERE activity_id IS NOT NULL").fetch_all(&mut *db).await?;
        let sessions: Vec<(String, Uuid, Uuid)> = sqlx::query_as(
            "SELECT r.source_key, s.club_id, s.activity_id FROM platform.import_record r JOIN bookings.session s ON s.id = r.target_id WHERE r.source = $1 AND r.file = 'class_sessions'",
        )
        .bind(source)
        .fetch_all(&mut *db)
        .await?;
        Ok(Self {
            apart: apart.into_iter().map(|(c, a, here)| ((c, a), if here { Stand::Here } else { Stand::Take })).collect(),
            types: ids(db, source, "class_types").await?,
            sessions: sessions.into_iter().map(|(k, c, a)| (k, (c, a))).collect(),
        })
    }
}

impl Known {
    fn class(&self, club: Option<Uuid>, activity: Option<Uuid>) -> Stand {
        let apart = club.zip(activity).and_then(|key| self.classes.apart.get(&key)).copied();
        match (apart, self.at(club, "classes")) {
            (Some(Stand::Here), _) => Stand::Here,
            (_, stand) => stand,
        }
    }
    fn club(&self, key: &str) -> Option<Uuid> {
        self.clubs.get(key).copied().or_else(|| key.parse().ok())
    }
    fn at(&self, club: Option<Uuid>, area: &str) -> Stand {
        club.and_then(|c| self.runs.get(&(c, area.to_string()))).copied().unwrap_or(Stand::Take)
    }
    /// A person's data at one club.
    fn of(&self, club: Option<Uuid>, person: Option<Uuid>, area: &str) -> Stand {
        if club.zip(person).is_some_and(|(c, p)| self.here.contains(&(p, c))) { Stand::Here } else { self.at(club, area) }
    }

    /// The same answer as platform.person_runner in the database.
    fn person(&self, key: &str, area: &str, file: &HashMap<&str, (Option<&str>, Vec<&str>)>) -> Stand {
        let id = self.people.get(key).copied();
        let next = file.get(key).and_then(|f| f.0).and_then(|c| self.club(c));
        let stored = id.and_then(|p| self.homes.get(&p));
        // Somebody who changes to a club Harbor runs waits for a person here, so that both clubs know.
        for home in [stored.and_then(|s| s.0), next].into_iter().flatten() {
            let stand = self.of(Some(home), id, area);
            if stand != Stand::Take {
                return stand;
            }
        }
        if stored.map_or(next, |s| s.0).is_some() {
            return Stand::Take;
        }
        let mut clubs = stored.map(|s| s.1.clone()).unwrap_or_default();
        clubs.extend(file.get(key).into_iter().flat_map(|f| &f.1).filter_map(|c| self.club(c)));
        let all: Vec<Stand> = clubs.into_iter().map(|c| self.of(Some(c), id, area)).collect();
        if all.is_empty() || all.contains(&Stand::Take) {
            Stand::Take
        } else if all.contains(&Stand::Here) {
            Stand::Here
        } else {
            Stand::Frozen
        }
    }
}

/// Works out which rows of a checked folder may be written. `batch` is the import that would write them.
pub async fn reach(db: &mut PgConnection, checked: &Checked, batch: Option<Uuid>, last_for: Option<Uuid>, chosen: Option<&Chosen>) -> Result<Reach> {
    let mut out = Reach::default();
    let runs: Vec<(Uuid, String, bool, bool)> = sqlx::query_as(
        // A club follows one system. What another one sends for it is shown and not applied.
        "SELECT r.club_id, r.area, r.runner = 'here' OR EXISTS (SELECT 1 FROM platform.move o WHERE o.club_id = r.club_id AND o.state IN ('preparing', 'switched') AND o.source <> $2),
           EXISTS (SELECT 1 FROM platform.move m WHERE m.club_id = r.club_id AND m.state = 'preparing' AND m.frozen_at IS NOT NULL AND m.id IS DISTINCT FROM $1)
         FROM platform.run_by r WHERE r.activity_id IS NULL",
    )
    .bind(last_for)
    .bind(&checked.source)
    .fetch_all(&mut *db)
    .await?;
    let here: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT person_id, club_id FROM platform.person_here WHERE ended_at IS NULL AND since IS NOT NULL").fetch_all(&mut *db).await?;
    let runs: HashMap<(Uuid, String), Stand> = runs
        .into_iter()
        .filter_map(|(club, area, here, frozen)| {
            let stand = if here {
                Stand::Here
            } else if frozen {
                Stand::Frozen
            } else {
                return None;
            };
            Some(((club, area), stand))
        })
        .collect();
    let rows = |name: &str| checked.files.iter().find(|f| f.spec.name == name).map(|f| f.rows.as_slice()).unwrap_or_default();

    let ours: HashSet<Uuid> = match batch.filter(|_| !rows("payment_methods").is_empty()) {
        Some(batch) => sqlx::query_scalar(
            "SELECT c.id FROM platform.club c WHERE c.id <> ALL(platform.first_ways($1))
               AND NOT EXISTS (SELECT 1 FROM platform.run_by r WHERE r.club_id = c.id AND r.area = 'payments' AND r.activity_id IS NULL)",
        )
        .bind(batch)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect(),
        None => HashSet::new(),
    };
    let classes = Classes::read(db, &checked.source).await?;
    if !(runs.is_empty() && here.is_empty() && classes.apart.is_empty() && ours.is_empty()) {
        let source = checked.source.as_str();
        let own = |name: &str| rows(name).iter().filter_map(|r| Some((r.id.clone(), r.id.parse().ok()?))).collect::<HashMap<String, Uuid>>();
        let (clubs, people, memberships) = if source == HARBOR_SOURCE {
            (own("clubs"), own("people"), own("memberships"))
        } else {
            (ids(db, source, "clubs").await?, ids(db, source, "people").await?, ids(db, source, "memberships").await?)
        };
        let homes: Vec<(Uuid, Option<Uuid>, Vec<Uuid>)> = sqlx::query_as(
            "SELECT p.id, p.home_club_id, coalesce(array_agg(a.club_id) FILTER (WHERE a.club_id IS NOT NULL), '{}') FROM people.person p
             LEFT JOIN billing.account a ON a.person_id = p.id WHERE p.id = ANY($1) GROUP BY p.id",
        )
        .bind(people.values().copied().collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
        let held: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
            "SELECT m.id, m.club_id, a.person_id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = ANY($1)",
        )
        .bind(memberships.values().copied().collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
        let methods = if source == HARBOR_SOURCE { own("payment_methods") } else { ids(db, source, "payment_methods").await? };
        let accounts: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
            "SELECT m.id, a.club_id, a.person_id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE m.id = ANY($1)",
        )
        .bind(methods.values().copied().collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
        let accounts: HashMap<Uuid, (Uuid, Option<Uuid>)> = accounts.into_iter().map(|(m, c, p)| (m, (c, p))).collect();
        let known = Known {
            ways: methods.into_iter().filter_map(|(key, m)| Some((key, *accounts.get(&m)?))).collect(),
            ours,
            clubs,
            people,
            memberships,
            runs,
            classes,
            here: here.into_iter().collect(),
            homes: homes.into_iter().map(|(p, h, c)| (p, (h, c))).collect(),
            held: held.into_iter().map(|(m, c, p)| (m, (c, p))).collect(),
        };
        judge(checked, &known, &mut out);
    }
    if let Some(chosen) = chosen.filter(|c| !c.is_empty()) {
        choose::narrow(checked, chosen, &mut out.rows)?;
    }
    Ok(out)
}

fn judge(checked: &Checked, known: &Known, out: &mut Reach) {
    let rows = |name: &str| checked.files.iter().find(|f| f.spec.name == name).map(|f| f.rows.as_slice()).unwrap_or_default();
    let mut in_file: HashMap<&str, (Option<&str>, Vec<&str>)> = HashMap::new();
    for r in rows("people") {
        in_file.entry(&r.id).or_default().0 = r.text("home_club_id");
    }
    // People whom a club that is still followed needs, whatever their home club is.
    let mut needed: HashSet<&str> = HashSet::new();
    for (file, payer) in [("memberships", "payer_person_id"), ("payment_methods", "payer_person_id"), ("balances", "person_id")] {
        for r in rows(file) {
            if let (Some(p), Some(c)) = (r.text(payer), r.text("club_id")) {
                in_file.entry(p).or_default().1.push(c);
                if known.at(known.club(c), area_of(file)) == Stand::Take {
                    needed.insert(p);
                }
            }
        }
    }
    let mut membership: HashMap<&str, Stand> = HashMap::new();
    let payer = |r: &Row, column: &str| r.text(column).and_then(|p| known.people.get(p).copied());
    for r in rows("memberships") {
        let new = known.of(r.text("club_id").and_then(|c| known.club(c)), payer(r, "payer_person_id"), "memberships");
        let old = known.memberships.get(&r.id).and_then(|m| known.held.get(m)).map(|(c, p)| known.of(Some(*c), *p, "memberships"));
        membership.insert(&r.id, if old.is_some_and(|o| o != Stand::Take) { old.unwrap_or(new) } else { new });
    }
    for r in rows("membership_people") {
        if let (Some(p), Some(Stand::Take)) = (r.text("person_id"), r.text("membership_id").and_then(|m| membership.get(m))) {
            needed.insert(p);
        }
    }
    let class_of =
        |r: &Row| known.class(r.text("club_id").and_then(|c| known.club(c)), r.text("class_type_id").and_then(|t| known.classes.types.get(t).copied()));
    let sessions: HashMap<&str, Stand> = rows("class_sessions").iter().map(|r| (r.id.as_str(), class_of(r))).collect();
    let of_session = |key: &str| {
        let stored = known.classes.sessions.get(key).map(|(c, a)| known.class(Some(*c), Some(*a)));
        stored.or_else(|| sessions.get(key).copied()).unwrap_or(Stand::Take)
    };
    let stored = |key: &str| known.memberships.get(key).and_then(|m| known.held.get(m)).map(|(c, p)| known.of(Some(*c), *p, "memberships"));
    let person = |r: &Row, column: &str| r.text(column).map_or(Stand::Take, |p| known.person(p, "people", &in_file));
    let mut ways = HashSet::new();
    for f in &checked.files {
        let name = f.spec.name;
        let stands = f.rows.iter().filter_map(|r| {
            let stand = match name {
                "plans" => Stand::Take,
                "clubs" => known.at(known.club(&r.id), "people"),
                "people" => match known.person(&r.id, "people", &in_file) {
                    _ if !known.people.contains_key(&r.id) && needed.contains(r.id.as_str()) => Stand::Take,
                    stand => stand,
                },
                "households" => person(r, "primary_person_id"),
                "relationships" => person(r, "to_person_id"),
                "memberships" => membership.get(r.id.as_str()).copied().unwrap_or(Stand::Take),
                "membership_people" | "freezes" | "price_changes" => {
                    r.text("membership_id").and_then(|m| membership.get(m).copied().or_else(|| stored(m))).unwrap_or(Stand::Take)
                }
                "payment_methods" => {
                    // One that goes from one payer to another is taken from the first, who has a say as well.
                    let stored = known.ways.get(&r.id).copied();
                    let next = (r.text("club_id").and_then(|c| known.club(c)), payer(r, "payer_person_id"));
                    let stand = stored.map_or(Stand::Take, |(club, payer)| known.of(Some(club), payer, "payments"));
                    let stand = if stand == Stand::Take { known.of(next.0, next.1, "payments") } else { stand };
                    if stand == Stand::Take && stored.map(|s| s.0).into_iter().chain(next.0).any(|c| known.ours.contains(&c)) {
                        ways.insert(r.id.clone());
                        Stand::Here
                    } else {
                        stand
                    }
                }
                "invoices" | "payments" => known.of(r.text("club_id").and_then(|c| known.club(c)), payer(r, "payer_person_id"), "payments"),
                "balances" => known.of(r.text("club_id").and_then(|c| known.club(c)), payer(r, "person_id"), "payments"),
                // Made once and Harbor's from then on, so there is nothing to hold back.
                "class_types" | "rooms" | "coaches" => Stand::Take,
                "class_series" => class_of(r),
                "class_sessions" => of_session(&r.id),
                "class_bookings" => r.text("session_id").map_or(Stand::Take, of_session),
                _ => person(r, "person_id"),
            };
            (stand != Stand::Take).then(|| (r.id.clone(), stand))
        });
        let stands: HashMap<String, Stand> = stands.collect();
        if !stands.is_empty() {
            out.rows.insert(name, stands);
        }
    }
    out.ways = ways;
}

#[derive(Serialize, ToSchema)]
pub struct RunBy {
    pub club_id: Uuid,
    /// `people`, `memberships`, `payments`, `classes`, `documents` or `access`.
    pub area: String,
    pub name: String,
    /// `there` is the club's current system, which Harbor follows. `here` is Harbor.
    pub runner: String,
    /// The type of class, when it differs from the club's other classes.
    pub activity_id: Option<Uuid>,
    pub since: DateTime<Utc>,
    /// When the newest data from the current system was taken.
    pub data_from: Option<DateTime<Utc>>,
    /// The next update is overdue, so what is shown may be old.
    pub late: bool,
    /// Harbor runs payments, and still waits for the club to confirm that the current system bills nobody.
    pub waits_to_charge: bool,
    /// The move of the club, once somebody started one.
    pub move_id: Option<Uuid>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RunByFind {
    pub club_id: Option<Uuid>,
    /// Who runs this person, who may have moved before the club.
    pub person_id: Option<Uuid>,
}

/// Who runs each kind of data at each club that is moving or has moved. A club that is not listed was always run by Harbor.
/// Who runs the payments of a club is listed for `billing.read`, and with `person_id` for `accounts.read`.
#[utoipa::path(get, path = "/v1/run-by", operation_id = "listRunBy", tag = "Moving data", params(RunByFind), responses((status = 200, body = [RunBy]), (status = 403, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<RunByFind>) -> Result<Json<Vec<RunBy>>> {
    let clubs = caller.clubs("people.read").or_else(|_| caller.clubs("billing.read"))?;
    let money = caller.clubs_or_none(if q.person_id.is_some() { "accounts.read" } else { "billing.read" });
    #[derive(FromRow)]
    struct Line {
        club_id: Uuid,
        area: String,
        runner: String,
        activity_id: Option<Uuid>,
        since: DateTime<Utc>,
        charge_from: Option<DateTime<Utc>>,
        data_from: Option<DateTime<Utc>>,
        late: bool,
        move_id: Option<Uuid>,
    }
    let lines: Vec<Line> = sqlx::query_as(
        "SELECT r.club_id, r.area, CASE WHEN $3::uuid IS NULL THEN r.runner ELSE coalesce(platform.runner(r.club_id, r.area, $3), r.runner) END AS runner, r.activity_id, r.since,
           CASE WHEN $3::uuid IS NULL THEN r.charge_from WHEN platform.may_charge(r.club_id, $3) THEN r.since END AS charge_from, last.taken AS data_from,
           coalesce(f.stopped_at IS NULL AND last.taken < now() - make_interval(mins => f.every_minutes * 2), false) AS late, m.id AS move_id
         FROM platform.run_by r
         LEFT JOIN platform.move m ON m.club_id = r.club_id AND m.state IN ('preparing', 'switched')
         LEFT JOIN platform.feed f ON f.source = m.source
         LEFT JOIN LATERAL (SELECT max(coalesce(b.taken_at, b.created_at)) AS taken FROM platform.import_batch b WHERE b.source = m.source AND b.state = 'done') last ON true
         WHERE ($1::uuid IS NULL OR r.club_id = $1) AND ($2::uuid[] IS NULL OR r.club_id = ANY($2)) ORDER BY r.club_id, r.area, r.activity_id NULLS FIRST",
    )
    .bind(q.club_id)
    .bind(clubs)
    .bind(q.person_id)
    .fetch_all(&app.pool)
    .await?;
    let of = |l: Line| {
        let follows = l.runner == "there";
        RunBy {
            name: area_name(&l.area).into(),
            data_from: l.data_from.filter(|_| follows),
            late: l.late && follows,
            waits_to_charge: l.area == "payments" && !follows && l.charge_from.is_none(),
            move_id: l.move_id,
            club_id: l.club_id,
            area: l.area,
            runner: l.runner,
            activity_id: l.activity_id,
            since: l.since,
        }
    };
    let seen = |l: &Line| l.area != "payments" || money.as_ref().is_none_or(|at| at.contains(&l.club_id));
    Ok(Json(lines.into_iter().filter(seen).map(of).collect()))
}

/// Keeps a change that came for something Harbor runs, once for each version of it.
pub async fn keep_incoming(db: &mut PgConnection, source: &str, file: &str, batch: Uuid, rows: &[Value]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO platform.incoming_change (id, source, file, source_key, club_id, person_id, values, fingerprint, batch_id)
         SELECT gen_random_uuid(), $1, $2, r.key,
           coalesce(club.target_id, (SELECT m.club_id FROM platform.import_record im JOIN memberships.membership m ON m.id = im.target_id WHERE im.source = $1 AND im.file = 'memberships' AND im.source_key = r.membership),
             (SELECT s.club_id FROM platform.import_record i JOIN bookings.session s ON s.id = i.target_id WHERE i.source = $1 AND i.file = 'class_sessions' AND i.source_key = r.session),
             (SELECT p.home_club_id FROM people.person p WHERE p.id = person.target_id)),
           person.target_id, r.values, r.fingerprint, $3
         FROM jsonb_to_recordset($4) r(key text, club text, person text, membership text, session text, values jsonb, fingerprint text)
         LEFT JOIN platform.import_record club ON club.source = $1 AND club.file = 'clubs' AND club.source_key = r.club
         LEFT JOIN platform.import_record person ON person.source = $1 AND person.file = 'people' AND person.source_key = r.person
         ON CONFLICT (source, file, source_key, fingerprint) DO NOTHING",
    )
    .bind(source)
    .bind(file)
    .bind(batch)
    .bind(Value::Array(rows.to_vec()))
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_left_out_is_not_written_and_says_nothing_about_who_charges() {
        let mut reach =
            Reach { rows: HashMap::from([("memberships", HashMap::from([("m1".to_string(), Stand::Here)]))]), ways: HashSet::from(["w1".to_string()]) };
        reach.leave_out("memberships", "m1".into());
        reach.leave_out("membership_people", "m2".into());
        assert_eq!([reach.of("memberships", "m1"), reach.of("membership_people", "m2")], [Stand::NotChosen; 2]);
        // The same number in another file, and other rows of the same one, are written as before.
        assert_eq!([reach.of("memberships", "m2"), reach.of("payment_methods", "m1")], [Stand::Take; 2]);
        assert_eq!((reach.always_ours("w1"), reach.always_ours("m1")), (true, false));
    }
}
