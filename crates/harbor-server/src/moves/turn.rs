//! Harbor taking over a club, some of its people or some of its classes, and handing them back.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::moving::{CLASS_PARTS, Tie};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::handback::{self, Scope, Snapshot};
use super::{MoveRow, again, alone, balances, changing_hands, choose, classes, csv_file, handed_out, hold, joins, no_load, noted, one, payers, shares, steps};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::billing::by_itself::{self, DecideByItself};
use crate::billing::runs::Before;
use crate::billing::{debts, invoices, owed, payments, settings};
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::connected::{debits, quiet, rehearsal};
use crate::db::not_long;
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::zip_up;
use crate::moving_payments::ready::{payers_of, payments_ready};
use crate::schedule::lock_schedule;

#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct Turn {
    pub id: Uuid,
    /// `club`, `people` or `classes`.
    pub what: String,
    pub name: String,
    pub rehearsal: bool,
    pub activities: Vec<Uuid>,
    /// `switching`, `switched`, `returning`, `back`, `stopped` or `closed`.
    pub state: String,
    pub failure: Option<String>,
    /// It takes longer than it should, or Harbor could not come to its end. A person can go on with it.
    pub stands_still: bool,
    pub started_by: Option<String>,
    pub started_at: DateTime<Utc>,
    pub switched_at: Option<DateTime<Utc>>,
    /// Who said that the previous system bills none of them any more. The export that is compared before the first charge
    /// has to be made after that.
    pub off_by: Option<String>,
    pub off_at: Option<DateTime<Utc>>,
    /// Who let Harbor charge them. It charges nobody before that.
    pub confirmed_by: Option<String>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub why_back: Option<String>,
    pub returned_at: Option<DateTime<Utc>>,
    /// People moved by name, for a turn of people.
    pub people: i64,
    /// Changes made in Harbor that the other system does not have yet.
    pub open_changes: i64,
}

const TURN: &str = "SELECT t.id, t.what, t.name, t.rehearsal, t.activities, t.state, t.failure, platform.stands_still(t) AS stands_still, t.started_by ->> 'name' AS started_by, t.started_at, t.switched_at,
      coalesce(t.off_by, t.confirmed_by) ->> 'name' AS off_by, coalesce(t.off_at, t.confirmed_at) AS off_at, t.confirmed_by ->> 'name' AS confirmed_by, t.confirmed_at, t.why_back, t.returned_at, (SELECT count(*) FROM platform.person_here h WHERE h.turn_id = t.id) AS people,
      (SELECT count(*) FROM platform.move_change c WHERE c.turn_id = t.id AND c.state = 'open') AS open_changes FROM platform.move_turn t";

pub(crate) async fn of(db: &mut PgConnection, move_id: Uuid) -> Result<Vec<Turn>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{TURN} WHERE t.move_id = $1 ORDER BY t.started_at DESC, t.id DESC"))).bind(move_id).fetch_all(db).await?)
}

pub(super) async fn turn(db: &mut PgConnection, move_id: Uuid, id: Uuid) -> Result<Turn> {
    let found = sqlx::query_as(crate::db::fixed(format!("{TURN} WHERE t.move_id = $1 AND t.id = $2"))).bind(move_id).bind(id).fetch_optional(db).await?;
    found.ok_or_else(|| Error::not_found("switch"))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MoveFreeze {
    pub frozen: bool,
}

/// Stop the regular imports from changing this club, so that only its last import can, or let them again.
#[utoipa::path(put, path = "/v1/moves/{id}/freeze", operation_id = "freezeMove", tag = "Moving data", params(("id" = Uuid, Path)), request_body = MoveFreeze, responses((status = 200, body = MoveFreeze), (status = 409, body = Problem)))]
pub async fn freeze(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<MoveFreeze>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/freeze"));
    let tx = &mut change.tx;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "imports.run", id).await?;
    about.preparing()?;
    about.club()?;
    no_load(tx, about.source()?).await?;
    sqlx::query("UPDATE platform.move SET frozen_at = CASE WHEN $2 THEN coalesce(frozen_at, now()) END, last_import_id = CASE WHEN $2 THEN last_import_id END, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(body.frozen)
        .execute(&mut **tx)
        .await?;
    if body.frozen != about.frozen_at.is_some() {
        noted(tx, &caller.actor(), if body.frozen { "move.frozen" } else { "move.thawed" }, id, None, None, None).await?;
    }
    let answer = Answer::new(StatusCode::OK, 1, &body)?;
    change.finish(&app, answer).await
}

/// Which people to move before the rest of their club.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct WhichPeople {
    pub people: Vec<Uuid>,
    /// Everyone who pays for one of these plans at this club.
    pub plans: Vec<Uuid>,
    /// Family who stay behind. Never somebody who pays for one who comes.
    pub leave_out: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Coming {
    pub person_id: Uuid,
    pub name: String,
    /// Why they come along. Empty for the ones that were chosen.
    pub why: Option<String>,
    /// They pay, so whoever brings them cannot come without them.
    pub must: bool,
}

async fn coming(db: &mut PgConnection, club: Uuid, which: &WhichPeople) -> Result<Vec<Coming>> {
    let found = choose::in_harbor(db, club, &which.people, &which.plans, &which.leave_out).await?;
    let mut ids: Vec<Uuid> = match &found {
        Ok(all) => all.iter().filter_map(|c| c.id.parse().ok()).collect(),
        Err(split) => [&split.comes, &split.left_out].into_iter().filter_map(|i| i.parse().ok()).collect(),
    };
    ids.dedup();
    let names: HashMap<Uuid, String> =
        sqlx::query_as("SELECT id, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1)").bind(&ids).fetch_all(db).await?.into_iter().collect();
    let name = |id: &str| id.parse().ok().and_then(|id: Uuid| names.get(&id).cloned()).unwrap_or_else(|| id.into());
    let all = found.map_err(|s| choose::split_refused(&s, name))?;
    if all.is_empty() {
        return Err(Error::invalid("people", "Choose at least one member or plan."));
    }
    if let Some(unknown) = all.iter().find(|c| !c.id.parse().is_ok_and(|id: Uuid| names.contains_key(&id))) {
        return Err(Error::invalid("people", format!("There is no member with the id {}.", unknown.id)));
    }
    Ok(all
        .iter()
        .filter_map(|c| {
            Some(Coming {
                person_id: c.id.parse().ok()?,
                name: name(&c.id),
                why: c.because.as_ref().map(|(who, tie)| choose::in_words(*tie, &name(who))),
                must: c.because.as_ref().is_some_and(|(_, tie): &(String, Tie)| tie.must()),
            })
        })
        .collect())
}

/// Who comes along when these people move, and why. Changes nothing.
#[utoipa::path(post, path = "/v1/moves/{id}/people", operation_id = "whoComesAlong", tag = "Moving data", params(("id" = Uuid, Path)), request_body = WhichPeople, responses((status = 200, body = [Coming]), (status = 422, body = Problem)))]
pub async fn who(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<WhichPeople>) -> Result<Json<Vec<Coming>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "imports.run", id).await?;
    let Json(body) = body?;
    Ok(Json(coming(&mut db, about.club()?, &body).await?))
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NewTurn {
    /// `club` for all of it, `people` for some members first, `classes` for some types of class.
    pub what: String,
    /// Do everything and then go back. Nobody can be charged.
    #[serde(default)]
    pub rehearsal: bool,
    #[serde(default)]
    pub who: WhichPeople,
    #[serde(default)]
    pub activities: Vec<Uuid>,
}

#[derive(FromRow)]
struct LeftOpen {
    file: String,
    person: Option<String>,
    switched_at: Option<DateTime<Utc>>,
    open: i64,
    owed: bool,
    changed: bool,
}

/// What was changed in Harbor before it was given back, and is dealt with by nobody. The next switch would build on it.
async fn left_open(db: &mut PgConnection, about: &MoveRow, what: &str, people: &[Uuid]) -> Result<()> {
    let found: Vec<LeftOpen> = sqlx::query_as(
        "SELECT c.file, p.first_name || ' ' || p.last_name AS person, t.switched_at, count(*) OVER () AS open, bool_or(c.file = $4) OVER () AS owed, bool_or(c.file <> $4) OVER () AS changed
         FROM platform.move_change c JOIN platform.move_turn t ON t.id = c.turn_id LEFT JOIN people.person p ON p.id = c.person_id
         WHERE c.move_id = $1 AND c.state = 'open' AND NOT t.rehearsal
           AND CASE $2 WHEN 'classes' THEN starts_with(c.file, 'class_') WHEN 'people' THEN c.person_id = ANY($3) ELSE true END
         ORDER BY t.started_at DESC, t.id, p.last_name, p.first_name, c.file, c.id LIMIT 3",
    )
    .bind(about.id)
    .bind(what)
    .bind(people)
    .bind(handback::DEBTS)
    .fetch_all(&mut *db)
    .await?;
    let Some(first) = found.first() else { return Ok(()) };
    let which: Vec<String> = found
        .iter()
        .map(|c| match &c.person {
            // Who owes money is for those who may read about it.
            _ if c.file == handback::DEBTS => "a bill owed to Harbor".into(),
            Some(person) => format!("{person} ({})", c.file.replace('_', " ")),
            None => c.file.replace('_', " "),
        })
        .collect();
    let rest = first.open - found.len() as i64;
    let more = if rest > 0 { format!(" and {rest} more") } else { String::new() };
    let (head, them) = if first.open == 1 { ("One change".into(), "is still open") } else { (format!("{} changes", first.open), "are still open") };
    let place = match (first.changed, first.owed) {
        (true, true) => "Changes to enter and Amounts owed to Harbor",
        (false, true) => "Amounts owed to Harbor",
        _ => "Changes to enter",
    };
    let of = match first.switched_at {
        Some(at) => format!("the switch of {}", super::clock(db, about.club_id, at).await?),
        None => "that switch".into(),
    };
    Err(Error::conflict(format!(
        "{head} from the last time Harbor ran this {them}: {}{more}. Under History open {of}, and settle this under {place}.",
        which.join(", ")
    )))
}

async fn closed_gates(db: &mut PgConnection, about: &MoveRow) -> Result<()> {
    let (_, gates) = steps::now(db, about).await?;
    let shut: Vec<String> = gates.iter().filter(|g| !g.passed && g.passed_over.is_none()).map(|g| format!("{}: {}", g.title, g.evidence)).collect();
    if shut.is_empty() { Ok(()) } else { Err(Error::conflict(format!("This club cannot switch yet. {}", shut.join(" ")))) }
}

/// Refuses a switch as long as something is open that would leave somebody charged by both systems or by none. Asked when it
/// is pressed and again when it happens, because hours can lie in between.
/// `chosen` are the people or the types of class that go first.
async fn may_switch(db: &mut PgConnection, about: &MoveRow, what: &str, chosen: &[Uuid]) -> Result<()> {
    // Named first, because it is what somebody has to do now.
    left_open(db, about, what, chosen).await?;
    match what {
        "club" => {
            quiet::no_money_open(db, about.club()?, None).await?;
            Box::pin(closed_gates(db, about)).await?;
            rehearsal::no_open(db, about.club()?, None).await?;
            payers::settled(db, about, None).await
        }
        "people" => {
            quiet::no_money_open(db, about.club()?, Some(chosen)).await?;
            payers::settled(db, about, Some(chosen)).await?;
            all_can_pay(db, about, chosen).await
        }
        _ => {
            quiet::no_money_open(db, about.club()?, None).await?;
            // Their rules go with them. A group of people leaves the rules for classes with the club.
            rehearsal::no_open(db, about.club()?, Some(chosen)).await
        }
    }
}

/// Everyone who pays for these people comes along, and Harbor can charge each of them.
async fn all_can_pay(db: &mut PgConnection, about: &MoveRow, people: &[Uuid]) -> Result<()> {
    let club = about.club()?;
    if let Some(o) = joins::pays_from_outside(db, club, people).await? {
        let name = o.name;
        return Err(Error::conflict(if o.company {
            format!("{name} pays for these people too, and a company moves only with the whole club. Leave them out, or move them with the club.")
        } else {
            format!("{name} pays for these people too. Bring {name} along.")
        }));
    }
    let all = joins::payers(db, club, about.id).await?;
    let short: Vec<String> = all.into_iter().filter(|p| p.person_id.is_some_and(|id| people.contains(&id)) && !p.ready()).map(|p| p.name).collect();
    if short.is_empty() {
        return Ok(());
    }
    let shown = short.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    let more = if short.len() > 3 { format!(" and {} more", short.len() - 3) } else { String::new() };
    Err(Error::conflict(format!("Harbor cannot charge everyone yet: {shown}{more}. Match their payment methods, or give a reason.")))
}

/// Switch, or rehearse it. Read the move again until this is `switched`.
#[utoipa::path(post, path = "/v1/moves/{id}/turns", operation_id = "switchToHarbor", tag = "Moving data", params(("id" = Uuid, Path)), request_body = NewTurn, responses((status = 202, body = Turn), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn start(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewTurn>) -> Result<Answer> {
    caller.need("imports.run")?;
    caller.person()?;
    let Json(body) = body?;
    if !body.rehearsal {
        caller.just_proved()?;
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/turns"));
    let tx = &mut change.tx;
    not_long(tx).await?;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "imports.run", id).await?;
    about.preparing()?;
    let club = about.club()?;
    no_load(tx, about.source()?).await?;
    if body.rehearsal {
        let passes: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.connected WHERE club_id = $1 AND areas <> '{}')").bind(club).fetch_one(&mut **tx).await?;
        if passes {
            return Err(Error::conflict(
                "Harbor sends the changes of this club to your current system, and a rehearsal would interrupt that. Turn off the connected data, rehearse, and then turn it on again.",
            ));
        }
    }
    let new = Uuid::now_v7();
    let mut people = Vec::new();
    let name = match body.what.as_str() {
        "club" => {
            let live: Option<bool> = sqlx::query_scalar(
                "SELECT rehearsal FROM platform.move_turn WHERE move_id = $1 AND what = 'club' AND state IN ('switching', 'switched', 'returning')",
            )
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
            match live {
                Some(true) => return Err(Error::conflict("A rehearsal is still open. Go back with it first.")),
                Some(false) => return Err(Error::conflict("This club is switching already.")),
                None if !body.rehearsal => may_switch(tx, &about, "club", &[]).await?,
                None => {}
            }
            about.name.clone()
        }
        "people" => {
            people = coming(tx, club, &body.who).await?;
            let ids: Vec<Uuid> = people.iter().map(|p| p.person_id).collect();
            let already: Option<(Uuid, String)> = sqlx::query_as(
                "SELECT p.id, p.first_name || ' ' || p.last_name FROM people.person p WHERE p.id = ANY($1) AND (EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = p.id AND h.club_id = $2 AND h.ended_at IS NULL)
                   OR platform.runner($2, 'payments', p.id) IS DISTINCT FROM 'there') LIMIT 1",
            )
            .bind(&ids)
            .bind(club)
            .fetch_optional(&mut **tx)
            .await?;
            if let Some((who, name)) = already {
                let way_out = match people.iter().find(|p| p.person_id == who && p.must).and_then(|p| p.why.as_ref()) {
                    Some(why) => format!(" {why}, so they move together. Move the whole club, or try again once that has ended."),
                    None => String::new(),
                };
                return Err(Error::conflict(format!("{name} is run by Harbor already.{way_out}")));
            }
            if !body.rehearsal {
                may_switch(tx, &about, "people", &ids).await?;
            }
            match ids.len() {
                1 => people[0].name.clone(),
                n => format!("{} and {} more", people[0].name, n - 1),
            }
        }
        "classes" => {
            let known = joins::classes(tx, club, about.source.as_deref()).await?;
            let chosen: Vec<_> = known.iter().filter(|k| body.activities.contains(&k.activity_id)).collect();
            if chosen.is_empty() || chosen.len() != body.activities.len() {
                return Err(Error::invalid("activities", "Choose types of class that have a time ahead at this club."));
            }
            if let Some(k) = chosen.iter().find(|k| k.runner.as_deref() != Some("there")) {
                return Err(Error::conflict(format!("{} is run by Harbor already.", k.name)));
            }
            if !body.rehearsal {
                may_switch(tx, &about, "classes", &body.activities).await?;
            }
            chosen.iter().map(|k| k.name.as_str()).collect::<Vec<_>>().join(", ")
        }
        _ => return Err(Error::invalid("what", "Say club, people or classes.")),
    };
    sqlx::query("INSERT INTO platform.move_turn (id, move_id, what, name, rehearsal, activities, started_by) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(new)
        .bind(id)
        .bind(&body.what)
        .bind(name)
        .bind(body.rehearsal)
        .bind(if body.what == "classes" { body.activities.clone() } else { Vec::new() })
        .bind(caller.actor())
        .execute(&mut **tx)
        .await?;
    for p in &people {
        sqlx::query("INSERT INTO platform.person_here (turn_id, person_id, why, club_id) VALUES ($1, $2, $3, $4)")
            .bind(new)
            .bind(p.person_id)
            .bind(&p.why)
            .bind(club)
            .execute(&mut **tx)
            .await?;
    }
    noted(
        tx,
        &caller.actor(),
        if body.rehearsal { "move.rehearsal_started" } else { "move.switch_started" },
        id,
        None,
        None,
        Some(json!({ "turn": new, "what": body.what, "rehearsal": body.rehearsal, "people": people.len() })),
    )
    .await?;
    let answer = Answer::new(StatusCode::ACCEPTED, 1, &turn(tx, id, new).await?)?;
    let answer = change.finish(&app, answer).await?;
    app.start(Job::Turn(new)).await?;
    Ok(answer)
}

/// Stop a switch that has not happened yet. Nothing has changed then.
#[utoipa::path(post, path = "/v1/moves/{id}/turns/{turn}/stop", operation_id = "stopSwitch", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, body = Turn), (status = 409, body = Problem)))]
pub async fn stop(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Json<Turn>> {
    caller.need("imports.run")?;
    caller.person()?;
    let mut tx = app.pool.begin().await?;
    alone(&mut tx, false).await?;
    hold(&mut tx, &caller, "imports.run", id).await?;
    if !stop_now(&mut tx, at, "Somebody stopped it.").await? {
        let state = turn(&mut tx, id, at).await?.state;
        if state != "stopped" {
            return Err(Error::conflict("It has switched already. Go back to undo it."));
        }
    } else {
        noted(&mut tx, &caller.actor(), "move.switch_stopped", id, None, None, Some(json!({ "turn": at }))).await?;
    }
    let now = turn(&mut tx, id, at).await?;
    tx.commit().await?;
    Ok(Json(now))
}

async fn stop_now(db: &mut PgConnection, id: Uuid, why: &str) -> Result<bool> {
    let stopped = sqlx::query("UPDATE platform.move_turn SET state = 'stopped', failure = $2 WHERE id = $1 AND state = 'switching'")
        .bind(id)
        .bind(why)
        .execute(&mut *db)
        .await?;
    if stopped.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("UPDATE platform.person_here SET ended_at = now() WHERE turn_id = $1 AND ended_at IS NULL").bind(id).execute(db).await?;
    Ok(true)
}

#[derive(FromRow)]
struct Work {
    move_id: Uuid,
    what: String,
    rehearsal: bool,
    activities: Vec<Uuid>,
    state: String,
    snapshot_key: Option<String>,
    started_by: Value,
    returned_by: Option<Value>,
}

/// Finishes a switch or a way back. Safe to run again, and at the same time as itself: each happens in
/// one transaction, so it is either done or not begun.
pub async fn run(app: &App, id: Uuid) -> Result<()> {
    match Box::pin(run_now(app, id)).await {
        // A database that is busy says nothing about the switch, so that is tried again.
        Err(Error::Told(p)) if p.status < 500 => {
            // Something it depends on changed since it was asked for.
            let mut tx = app.pool.begin().await?;
            alone(&mut tx, false).await?;
            if stop_now(&mut tx, id, &p.detail).await? {
                let of: Uuid = sqlx::query_scalar("SELECT move_id FROM platform.move_turn WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
                let harbor = json!({ "kind": "system", "name": "Harbor" });
                noted(&mut tx, &harbor, "move.switch_stopped", of, None, None, Some(json!({ "turn": id }))).await?;
            } else {
                sqlx::query("UPDATE platform.move_turn SET failure = $2 WHERE id = $1 AND state = 'returning'")
                    .bind(id)
                    .bind(&p.detail)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(())
        }
        other => other,
    }
}

async fn run_now(app: &App, id: Uuid) -> Result<()> {
    let club: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.club_id FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id WHERE t.id = $1 AND t.state = 'switching' AND m.club_id IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let Some(club) = club else { return Box::pin(change_hands(app, id)).await };
    let held = quiet::begin(app, club).await?;
    let ended = Box::pin(change_hands(app, id)).await;
    if held {
        quiet::end(app, club).await?;
    }
    ended?;
    // The switch has happened. What this leaves open is asked of a person.
    if let Err(e) = last_charges(app, club, id).await {
        tracing::error!(error = %e, "the other system could not be asked about payments");
    }
    Ok(())
}

/// Fills the list of last payments there as far as the other system can say. Whoever is left is asked of a person.
async fn last_charges(app: &App, club: Uuid, id: Uuid) -> Result<()> {
    let mut db = app.pool.acquire().await?;
    let row: Option<Turn> =
        sqlx::query_as(crate::db::fixed(format!("{TURN} WHERE t.id = $1 AND t.state = 'switched' AND NOT t.rehearsal AND t.what <> 'classes'")))
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    let Some(now) = row else { return Ok(()) };
    let about: MoveRow = sqlx::query_as(crate::db::fixed(format!("{} WHERE id = (SELECT move_id FROM platform.move_turn WHERE id = $1)", super::MOVE)))
        .bind(id)
        .fetch_one(&mut *db)
        .await?;
    let unsaid = off_payers(&mut db, &about, &now).await?.into_iter().filter(|p| p.last_charge == "not_said");
    let payers: Vec<(Uuid, Vec<Uuid>)> = unsaid.filter_map(|p| Some((p.person_id?, p.accounts))).collect();
    drop(db);
    debits::ask(app, club, id, &payers).await
}

async fn change_hands(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    again::at_it(&mut tx, id).await?;
    alone(&mut tx, false).await?;
    let work: Option<Work> = sqlx::query_as(
        "SELECT move_id, what, rehearsal, activities, state, snapshot_key, started_by, returned_by FROM platform.move_turn WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(work) = work else { return Ok(()) };
    let about: MoveRow = sqlx::query_as(crate::db::fixed(format!("{} WHERE id = $1 FOR UPDATE", super::MOVE))).bind(work.move_id).fetch_one(&mut *tx).await?;
    let (club, source) = (about.club()?, about.source()?.to_string());
    let scope = match work.what.as_str() {
        "club" => Scope::Club(club),
        "classes" => Scope::Classes(club, work.activities.clone()),
        _ => Scope::People(
            club,
            sqlx::query_scalar("SELECT person_id FROM platform.person_here WHERE turn_id = $1 ORDER BY person_id").bind(id).fetch_all(&mut *tx).await?,
        ),
    };
    match work.state.as_str() {
        "switching" => {
            no_load(&mut tx, &source).await?;
            lock_schedule(&mut tx, club).await?;
            changing_hands(&mut tx).await?;
            if !work.rehearsal {
                let chosen: &[Uuid] = match &scope {
                    Scope::People(_, chosen) | Scope::Classes(_, chosen) => chosen,
                    Scope::Club(_) => &[],
                };
                may_switch(&mut tx, &about, &work.what, chosen).await?;
            }
            let key = format!("moves/{}/{id}.json", work.move_id);
            let now = Box::pin(handback::snapshot(&mut tx, &scope, &source, None)).await?;
            app.files.put(&key, serde_json::to_vec(&now)?).await?;
            if about.keep_files && !work.rehearsal && work.what == "club" {
                keep_files(app, &mut tx, &about).await?;
            }
            let took: Vec<Uuid> = match work.what.as_str() {
                "club" => {
                    sqlx::query_scalar("UPDATE platform.run_by SET runner = 'here', since = now(), charge_from = NULL, version = version + 1 WHERE club_id = $1 AND runner = 'there' RETURNING id")
                        .bind(club)
                        .fetch_all(&mut *tx)
                        .await?
                }
                "classes" => {
                    sqlx::query_scalar(
                        "INSERT INTO platform.run_by AS r (id, club_id, area, activity_id, runner) SELECT gen_random_uuid(), $1, 'classes', a, 'here' FROM unnest($2::uuid[]) a
                         ON CONFLICT (club_id, area, activity_id) DO UPDATE SET runner = 'here', since = now(), version = r.version + 1 WHERE r.runner = 'there' RETURNING id",
                    )
                    .bind(club)
                    .bind(&work.activities)
                    .fetch_all(&mut *tx)
                    .await?
                }
                _ => {
                    sqlx::query("UPDATE platform.person_here SET since = now() WHERE turn_id = $1 AND ended_at IS NULL").bind(id).execute(&mut *tx).await?;
                    Vec::new()
                }
            };
            match &scope {
                Scope::Club(_) => classes::take_over(&mut tx, &work.started_by, club, None).await?,
                Scope::Classes(_, activities) => classes::take_over(&mut tx, &work.started_by, club, Some(activities)).await?,
                Scope::People(..) => {}
            }
            sqlx::query("UPDATE platform.move_turn SET state = 'switched', switched_at = now(), snapshot_key = $2, took = $3, failure = NULL WHERE id = $1")
                .bind(id)
                .bind(&key)
                .bind(took)
                .execute(&mut *tx)
                .await?;
            if work.what == "club" && !work.rehearsal {
                sqlx::query("UPDATE platform.move SET state = 'switched', switched_at = now(), version = version + 1, updated_at = now() WHERE id = $1")
                    .bind(work.move_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("UPDATE platform.club SET state = 'open' WHERE id = $1").bind(club).execute(&mut *tx).await?;
            }
            told(&mut tx, &work.started_by, if work.rehearsal { "move.rehearsed" } else { "move.switched" }, &work, id, club, 0).await?;
        }
        "returning" => {
            lock_schedule(&mut tx, club).await?;
            let key = work.snapshot_key.as_deref().unwrap_or_default();
            let before = app
                .files
                .get(key)
                .await?
                .ok_or_else(|| Error::conflict("What this club was at the switch cannot be read, so going back is on hold. Nothing is lost."))?;
            let mut before: Snapshot = serde_json::from_slice(&before)?;
            let now = Box::pin(handback::snapshot(&mut tx, &scope, &source, Some(&before))).await?;
            handback::known_there(&mut tx, &mut before, &now).await?;
            let mut changes = handback::diff(&before, &now);
            changes.extend(handback::beyond_the_rows(&mut tx, &now).await?);
            changes.extend(handback::owed_from_outside(&mut tx, id).await?);
            handback::keep(&mut tx, work.move_id, id, &source, &changes, &now).await?;
            Box::pin(handback::hand_over(&mut tx, id, &source, &scope, &now)).await?;
            sqlx::query("UPDATE platform.move_turn SET state = 'back', returned_at = now(), failure = NULL WHERE id = $1").bind(id).execute(&mut *tx).await?;
            if work.what == "club" {
                // The club follows again, so the next export has to be able to change it.
                sqlx::query("UPDATE platform.move SET state = 'preparing', switched_at = NULL, frozen_at = NULL, last_import_id = NULL, version = version + 1, updated_at = now() WHERE id = $1")
                    .bind(work.move_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("UPDATE platform.club SET state = 'planned' WHERE id = $1").bind(club).execute(&mut *tx).await?;
                if !work.rehearsal {
                    sqlx::query("UPDATE platform.move_pass SET ended_at = now() WHERE move_id = $1 AND ended_at IS NULL")
                        .bind(work.move_id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            let actor = work.returned_by.clone().unwrap_or_else(|| work.started_by.clone());
            told(&mut tx, &actor, "move.returned", &work, id, club, changes.len()).await?;
        }
        _ => return Ok(()),
    }
    tx.commit().await?;
    Ok(())
}

async fn told(db: &mut PgConnection, actor: &Value, action: &str, work: &Work, id: Uuid, club: Uuid, changes: usize) -> Result<()> {
    let what = json!({ "turn": id, "what": work.what, "club_id": club, "rehearsal": work.rehearsal, "changes": changes });
    let mut line = what.clone();
    line["started_by"] = actor.clone();
    if work.what == "people" && !work.rehearsal {
        let people: Vec<Uuid> =
            sqlx::query_scalar("SELECT person_id FROM platform.person_here WHERE turn_id = $1 ORDER BY person_id").bind(id).fetch_all(&mut *db).await?;
        line["part_of"] = json!(id);
        line["count"] = json!(people.len());
        let each = json!({ "club_id": club, "part_of": id, "started_by": actor });
        sqlx::query(
            "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id, after)
             SELECT i, $3, $4, 'move', $5, p, $6 FROM unnest($1::uuid[], $2::uuid[]) t (i, p)",
        )
        .bind(people.iter().map(|_| Uuid::now_v7()).collect::<Vec<_>>())
        .bind(&people)
        .bind(actor)
        .bind(if action == "move.returned" { "move.person_returned" } else { "move.person_switched" })
        .bind(work.move_id)
        .bind(each)
        .execute(&mut *db)
        .await?;
    }
    audit(db, actor, action, ("move", work.move_id), None, None, Some(line)).await?;
    event(db, actor, action, ("move", work.move_id), 1, what).await
}

/// Copies the files of the last import to where they stay.
async fn keep_files(app: &App, db: &mut PgConnection, about: &MoveRow) -> Result<()> {
    let files: Vec<(String, String)> =
        sqlx::query_as("SELECT name, object_key FROM platform.import_file WHERE batch_id = $1").bind(about.last_import_id).fetch_all(db).await?;
    for (name, key) in files {
        if let Some(bytes) = app.files.get(&key).await? {
            app.files.put(&format!("moves/{}/last-import/{name}", about.id), bytes).await?;
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct GoBack {
    pub reason: String,
    /// The `mark` of the list of shared bills, which says that the current system has all of them. Needed when there are any.
    #[serde(default)]
    pub shares: Option<String>,
}

/// Give them back to the current system. Harbor stops changing them at once, and lists all that changed since the switch.
#[utoipa::path(post, path = "/v1/moves/{id}/turns/{turn}/back", operation_id = "switchBack", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), request_body = GoBack, responses((status = 202, body = Turn), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn back(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>, headers: HeaderMap, body: Sent<GoBack>) -> Result<Answer> {
    caller.need("imports.run")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let why = super::Why { reason: body.reason.clone() }.text()?.to_string();
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/turns/{at}/back"));
    let tx = &mut change.tx;
    not_long(tx).await?;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "imports.run", id).await?;
    let now = turn(tx, id, at).await?;
    match now.state.as_str() {
        "switched" => {}
        "returning" => return Err(Error::conflict("It is going back already.")),
        "closed" => return Err(Error::conflict("This move is closed, so there is no way back from here. Harbor can still export everything.")),
        _ => return Err(Error::conflict("Harbor does not run this, so there is nothing to give back.")),
    }
    no_load(tx, about.source()?).await?;
    let whole: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.move_turn WHERE move_id = $1 AND what = 'club' AND state = 'switched')")
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
    if now.what != "club" && whole {
        return Err(Error::conflict("Harbor runs the whole club now. Go back with the club."));
    }
    changing_hands(tx).await?;
    // No new charge can begin now. One that has left may still be taken, and then both systems would.
    let open = joins::open_charges(tx, about.club()?, (now.what == "people").then_some(at)).await?;
    if now.what != "classes" && !open.is_empty() {
        let more = if open.len() > 10 { format!(" and {} more", open.len() - 10) } else { String::new() };
        let names = open.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
        return Err(Error::conflict(format!(
            "Payments are still on their way for {names}{more}. Ask again under Billing, and go back when each has an answer."
        )));
    }
    if now.what == "people"
        && !now.rehearsal
        && let Some((payer, stays)) = joins::pays_for_who_stays(tx, about.club()?, at).await?
    {
        return Err(Error::conflict(format!(
            "{payer} pays for {stays}, who stays in Harbor. After going back {payer} would be charged by the current system. End that part first, or go back with {stays} first."
        )));
    }
    joins::forget_due(tx, id, about.club()?, at, now.what == "people").await?;
    let shares = shares::were_told(tx, &about, &now, body.shares.as_deref()).await?;
    if now.what != "classes" && !now.rehearsal {
        let people: Option<Vec<Uuid>> = match now.what.as_str() {
            "people" => Some(
                sqlx::query_scalar("SELECT person_id FROM platform.person_here WHERE turn_id = $1 AND ended_at IS NULL").bind(at).fetch_all(&mut **tx).await?,
            ),
            _ => None,
        };
        owed::given_back(tx, about.club()?, people.as_deref()).await?;
    }
    // Nobody can change them in Harbor from here on, so the list of changes is complete.
    sqlx::query("UPDATE platform.run_by SET runner = 'there', since = now(), charge_from = NULL, version = version + 1 WHERE id = ANY(SELECT unnest(took) FROM platform.move_turn WHERE id = $1)")
        .bind(at)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE platform.person_here SET ended_at = now() WHERE turn_id = $1 AND ended_at IS NULL").bind(at).execute(&mut **tx).await?;
    sqlx::query("UPDATE platform.move_turn SET state = 'returning', returned_by = $2, why_back = $3, taken_up = 0, begun_at = now() WHERE id = $1")
        .bind(at)
        .bind(caller.actor())
        .bind(&why)
        .execute(&mut **tx)
        .await?;
    noted(tx, &caller.actor(), "move.return_started", id, None, None, Some(json!({ "turn": at, "reason": why, "shares": shares }))).await?;
    let answer = Answer::new(StatusCode::ACCEPTED, 1, &turn(tx, id, at).await?)?;
    let answer = change.finish(&app, answer).await?;
    app.start(Job::Turn(at)).await?;
    Ok(answer)
}

/// A payer to take out of the billing of the previous system.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct OffPayer {
    /// The person or the company.
    pub id: Uuid,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    pub old_id: Option<String>,
    pub name: String,
    /// What they pay for at this club.
    pub plans: String,
    /// What the previous system must go on billing them, because it is at another club.
    pub stays: Option<String>,
    /// `bank` or `card`, when Harbor knows how they paid there.
    pub pays_by: Option<String>,
    /// Whether their last payment there has ended: `settled`, `open`, `not_said` when a person has to say it, or
    /// `not_asked` for somebody who pays by card or by bill. Harbor bills nobody whose last payment is open.
    pub last_charge: String,
    /// The day on which it will have ended there. Harbor bills them from the day after.
    pub until: Option<NaiveDate>,
    pub reason: Option<String>,
    /// Harbor bills them nothing yet, because their last payment there is open or nobody has said how it ended.
    pub held: bool,
    /// What has fallen due for them so far and is billed nowhere. It is counted only for those who are held.
    pub held_minor: i64,
    pub currency: String,
    #[serde(skip)]
    pub accounts: Vec<Uuid>,
}

async fn off_payers(db: &mut PgConnection, about: &MoveRow, turn: &Turn) -> Result<Vec<OffPayer>> {
    let mut all: Vec<OffPayer> = sqlx::query_as(
        "WITH ours AS (
           SELECT w.payer, w.person_id, w.name, w.sorted_by, string_agg(DISTINCT CASE WHEN w.own THEN c.name ELSE 'a part of ' || c.name END, ', ') AS plans,
             coalesce(array_agg(DISTINCT w.account_id) FILTER (WHERE w.account_id IS NOT NULL), '{}') AS accounts, bool_or(w.collect = 'charge') AS charged
           FROM platform.who_pays($2) w JOIN memberships.membership m ON m.id = w.membership_id JOIN catalog.plan c ON c.id = m.plan_id JOIN billing.account own ON own.id = m.account_id
           WHERE ((m.state <> 'ended' AND (w.ends_on IS NULL OR w.ends_on >= (SELECT platform.today($2)))) OR platform.last_charge_open(w.account_id))
             AND CASE WHEN $4 = 'people' THEN EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = $1 AND h.person_id = w.person_id)
               -- Somebody who came earlier may pay a part for a member who comes only now.
               ELSE NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = w.person_id AND h.club_id = $2 AND h.ended_at IS NULL)
                 OR NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = own.person_id AND h.club_id = $2 AND h.ended_at IS NULL) END
           GROUP BY 1, 2, 3, 4),
         elsewhere AS (
           SELECT w.payer, string_agg(DISTINCT CASE WHEN w.own THEN '' ELSE 'a part of ' END || c.name || ' at ' || b.name, ', ') AS stays
           FROM platform.club b CROSS JOIN LATERAL platform.who_pays(b.id) w JOIN memberships.membership m ON m.id = w.membership_id JOIN catalog.plan c ON c.id = m.plan_id
           WHERE b.id <> $2 AND m.state <> 'ended' AND (w.ends_on IS NULL OR w.ends_on >= platform.today(b.id)) AND w.payer IN (SELECT payer FROM ours)
             AND platform.runner(b.id, 'payments', w.person_id) = 'there'
           GROUP BY 1)
         SELECT x.*, x.last_charge IN ('open', 'not_said') AS held, 0::bigint AS held_minor, (SELECT currency::text FROM platform.club WHERE id = $2) AS currency FROM (
         SELECT o.payer AS id, o.person_id, (SELECT source_key FROM platform.import_record r WHERE r.source = $3 AND r.file = 'people' AND r.target_id = o.person_id LIMIT 1) AS old_id,
           o.name, o.plans, e.stays, o.accounts, o.sorted_by, p.kind AS pays_by, l.until, l.reason,
           CASE WHEN l.open THEN 'open' WHEN l.open IS NOT NULL THEN 'settled' WHEN o.charged AND NOT $5 AND p.kind IS DISTINCT FROM 'card' THEN 'not_said' ELSE 'not_asked' END AS last_charge
         FROM ours o LEFT JOIN elsewhere e ON e.payer = o.payer
         LEFT JOIN LATERAL (SELECT kind FROM billing.payment_method WHERE account_id = ANY(o.accounts) AND ended_at IS NULL ORDER BY kind LIMIT 1) p ON true
         LEFT JOIN LATERAL (SELECT bool_or(x.open) AS open, max(x.until) AS until, (array_agg(x.reason ORDER BY x.said_at DESC))[1] AS reason
           FROM platform.last_charge_now x WHERE x.account_id = ANY(o.accounts)) l ON true) x
         ORDER BY x.sorted_by, x.id",
    )
    .bind(turn.id)
    .bind(about.club_id)
    .bind(&about.source)
    .bind(&turn.what)
    // Whoever joined in Harbor after the confirmation never paid there.
    .bind(turn.confirmed_at.is_some())
    .fetch_all(&mut *db)
    .await?;
    let held: Vec<Uuid> = all.iter().filter(|p| p.held).map(|p| p.id).collect();
    if held.is_empty() {
        return Ok(all);
    }
    let club = about.club()?;
    let theirs: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT membership_id FROM platform.who_pays($1) WHERE payer = ANY($2)").bind(club).bind(&held).fetch_all(&mut *db).await?;
    let owed = joins::owed_now(db, club, &theirs).await?;
    let mut due: HashMap<Uuid, i64> = HashMap::new();
    for part in joins::parts(db, club, &owed, Before::Bills(&[])).await? {
        *due.entry(part.payer).or_default() += part.minor;
    }
    for payer in all.iter_mut().filter(|p| p.held) {
        payer.held_minor = due.get(&payer.id).copied().unwrap_or(0).max(0);
    }
    Ok(all)
}

/// Everyone the previous system must stop billing, as a spreadsheet for whoever does it there.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/payers.csv", operation_id = "payersToTakeOffFile", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn payers_file(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Response> {
    caller.need("billing.read")?;
    caller.proved_person()?;
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = turn(&mut db, id, at).await?;
    let rows = off_payers(&mut db, &about, &at).await?;
    handed_out(&mut db, &caller, id, "payers", Some(rows.len())).await?;
    csv_file(
        "stop-billing-these.csv",
        &["number", "name", "stop billing", "goes on there", "pays by", "last payment there"],
        rows.into_iter().map(|p| {
            let last = match (p.last_charge.as_str(), p.until) {
                ("open", Some(day)) => format!("open until {day}"),
                ("not_said", _) => "please check".into(),
                ("not_asked", _) => String::new(),
                (state, _) => state.into(),
            };
            vec![p.old_id.unwrap_or_default(), p.name, p.plans, p.stays.unwrap_or_default(), p.pays_by.unwrap_or_default(), last]
        }),
    )
}

/// The same list.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/payers", operation_id = "listPayersToTakeOff", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, body = [OffPayer])))]
pub async fn payers(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Json<Vec<OffPayer>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = turn(&mut db, id, at).await?;
    Ok(Json(off_payers(&mut db, &about, &at).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AllOff {
    /// How many payers are on the list you worked through. Harbor refuses when its list has another number.
    pub payers: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LastCharge {
    /// Who this is said about, by the ids of the list.
    pub payers: Vec<Uuid>,
    /// True when it was collected and cannot come back, or when nothing is on its way.
    pub settled: bool,
    /// The day on which it will have ended. Leave it out when nobody knows yet.
    pub until: Option<NaiveDate>,
    /// How you know.
    pub reason: String,
}

async fn say_last(tx: &mut PgConnection, turn: Uuid, payer: &OffPayer, (settled, until, reason): (bool, Option<NaiveDate>, &str), actor: &Value) -> Result<()> {
    sqlx::query("UPDATE platform.last_charge SET ended_at = now() WHERE account_id = ANY($1) AND ended_at IS NULL")
        .bind(&payer.accounts)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO platform.last_charge (id, turn_id, account_id, settled, until, reason, said_by) SELECT gen_random_uuid(), $1, unnest($2::uuid[]), $3, $4, $5, $6",
    )
    .bind(turn)
    .bind(&payer.accounts)
    .bind(settled)
    .bind(until)
    .bind(reason)
    .bind(actor)
    .execute(tx)
    .await?;
    Ok(())
}

/// Say how the last payment of these payers in the previous system ended. While it is open, Harbor bills them nothing.
#[utoipa::path(put, path = "/v1/moves/{id}/turns/{turn}/last-charges", operation_id = "sayLastCharge", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), request_body = LastCharge, responses((status = 200, body = [OffPayer]), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn last_charge(
    State(app): State<App>,
    caller: Caller,
    Path((id, at)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<LastCharge>,
) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let why = body.reason.trim();
    if why.is_empty() {
        return Err(Error::invalid("reason", "Say how you know."));
    }
    if body.settled && body.until.is_some() {
        return Err(Error::invalid("until", "Choose either that it has ended or the day on which it ends."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/turns/{at}/last-charges"));
    let tx = &mut change.tx;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "billing.write", id).await?;
    let now = turn(tx, id, at).await?;
    if now.rehearsal || now.what == "classes" || !matches!(now.state.as_str(), "switched" | "closed") {
        return Err(Error::conflict("Harbor does not bill these people, so there is nothing to say."));
    }
    let club = about.club()?;
    let (today,): (NaiveDate,) = sqlx::query_as("SELECT platform.today(id) FROM platform.club WHERE id = $1").bind(club).fetch_one(&mut **tx).await?;
    if body.until.is_some_and(|day| day < today || day > today + chrono::Days::new(90)) {
        return Err(Error::invalid("until", "Choose a day from today on, and within 90 days."));
    }
    let (actor, listed) = (caller.actor(), off_payers(tx, &about, &now).await?);
    let which: std::collections::BTreeSet<Uuid> = body.payers.iter().copied().collect();
    for payer in &which {
        let Some(payer) = listed.iter().find(|p| p.id == *payer && !p.accounts.is_empty()) else {
            return Err(Error::invalid("payers", "One of these is not on the list any more. Read it again."));
        };
        say_last(tx, at, payer, (body.settled, body.until, why), &actor).await?;
        let what = if body.settled { "last_charge.settled" } else { "last_charge.open" };
        let after = json!({ "club_id": club, "reason": why, "until": body.until, "part_of": at });
        audit(tx, &actor, what, (if payer.person_id.is_some() { "person" } else { "company" }, payer.id), payer.person_id, None, Some(after)).await?;
    }
    if which.len() > 1 {
        let after = json!({ "club_id": club, "reason": why, "until": body.until, "part_of": at, "count": which.len() });
        audit(tx, &actor, "last_charge.said", ("move", id), None, None, Some(after)).await?;
    }
    let answer = Answer::new(StatusCode::OK, 1, &off_payers(tx, &about, &now).await?)?;
    change.finish(&app, answer).await
}

fn as_listed(listed: usize, said: i64) -> Result<()> {
    if i64::try_from(listed).is_ok_and(|n| n == said) {
        return Ok(());
    }
    Err(Error::invalid("payers", format!("There are {listed} payers on the list now, not {said}. Open the list again and go through what is new.")))
}

fn bills(turn: &Turn) -> Result<()> {
    if turn.rehearsal || turn.what == "classes" || !matches!(turn.state.as_str(), "switched" | "closed") {
        return Err(Error::conflict("Harbor does not bill these people, so there is nothing to confirm."));
    }
    Ok(())
}

/// Say that the previous system bills none of these payers any more. Harbor charges nobody yet: first it compares an export made after this.
#[utoipa::path(post, path = "/v1/moves/{id}/turns/{turn}/off", operation_id = "sayBillingIsOff", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), request_body = AllOff, responses((status = 200, body = Turn), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn off(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>, headers: HeaderMap, body: Sent<AllOff>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/turns/{at}/off"));
    let tx = &mut change.tx;
    not_long(tx).await?;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "billing.write", id).await?;
    let now = turn(tx, id, at).await?;
    bills(&now)?;
    if now.confirmed_at.is_none() {
        let listed: Vec<Uuid> = off_payers(tx, &about, &now).await?.into_iter().map(|p| p.id).collect();
        as_listed(listed.len(), body.payers)?;
        sqlx::query("UPDATE platform.move_turn SET off_by = $2, off_at = clock_timestamp(), off_payers = $3 WHERE id = $1")
            .bind(at)
            .bind(caller.actor())
            .bind(&listed)
            .execute(&mut **tx)
            .await?;
        noted(tx, &caller.actor(), "move.said_off", id, None, None, Some(json!({ "turn": at, "payers": listed.len() }))).await?;
    }
    let answer = Answer::new(StatusCode::OK, 1, &turn(tx, id, at).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Confirm {
    /// How many payers are on the list you worked through. Harbor refuses when its list has another number.
    pub payers: i64,
    /// When the compared export was made. Needed only when its files do not say it.
    #[serde(default)]
    pub made_at: Option<DateTime<Utc>>,
    /// How you know that the last payment there has ended for everybody of whom nobody said it yet. Without this Harbor
    /// bills those payers only once somebody has said it. It does not wait for them with the others.
    #[serde(default)]
    pub settled: Option<String>,
    /// Whether Harbor bills the club by itself from its second run on. The first one is started by a person. Left out, nothing is
    /// decided. It counts when the whole club moved, and takes `settings.manage`.
    #[serde(default)]
    pub bills_by_itself: Option<bool>,
}

/// Let Harbor charge these payers. Everything has to agree with an export made after the previous system was said to bill none of them.
#[utoipa::path(post, path = "/v1/moves/{id}/turns/{turn}/confirm", operation_id = "confirmOffBilling", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), request_body = Confirm, responses((status = 200, body = Turn), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn confirm(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>, headers: HeaderMap, body: Sent<Confirm>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    if body.bills_by_itself.is_some() {
        caller.need("settings.manage")?;
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/turns/{at}/confirm"));
    let tx = &mut change.tx;
    not_long(tx).await?;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "billing.write", id).await?;
    let now = turn(tx, id, at).await?;
    bills(&now)?;
    if now.confirmed_at.is_none() {
        shares::settled(tx, &about).await?;
        if let Some(people) = payers::people(tx, &now).await?
            && let Some(joins::Outside { name, .. }) = joins::pays_from_outside(tx, about.club()?, &people).await?
        {
            return Err(Error::conflict(format!(
                "{name} pays for these people and is still charged by the current system. End that part in Harbor, or wait until {name} has moved as well."
            )));
        }
        let listed = off_payers(tx, &about, &now).await?;
        let settled = body.settled.as_deref().map(str::trim).filter(|v| !v.is_empty());
        let due = unbilled(tx, &about, &now).await?.iter().filter(|d| d.reason.is_none()).count();
        if due > 0 {
            let open = if due == 1 { "one membership".into() } else { format!("{due} memberships") };
            return Err(Error::conflict(format!(
                "It is open who billed some days of {open}. Say it for each, so that nobody pays twice and nobody is missed."
            )));
        }
        let people = payers::people(tx, &now).await?;
        balances::settled(tx, &about, people.as_deref()).await?;
        payers::agree(tx, &about, people.as_deref()).await?;
        as_listed(listed.len(), body.payers)?;
        let payers = payers_of(tx, at).await?;
        payments_ready(tx, about.club()?, payers.as_deref()).await?.or_refuse()?;
        let compared = made_since(tx, &about, &now, &listed, body.made_at).await?;
        sqlx::query("UPDATE platform.move_turn SET confirmed_by = $2, confirmed_at = now() WHERE id = $1")
            .bind(at)
            .bind(caller.actor())
            .execute(&mut **tx)
            .await?;
        if now.what == "club" {
            sqlx::query("UPDATE platform.run_by SET charge_from = now(), version = version + 1 WHERE club_id = $1 AND area = 'payments' AND runner = 'here'")
                .bind(about.club_id)
                .execute(&mut **tx)
                .await?;
        } else {
            sqlx::query("UPDATE platform.person_here SET charge_from = now() WHERE turn_id = $1 AND ended_at IS NULL").bind(at).execute(&mut **tx).await?;
        }
        // Whoever nobody said anything about is not billed yet. The others do not wait for them.
        let unsaid: Vec<&OffPayer> = listed.iter().filter(|p| p.last_charge == "not_said").collect();
        for payer in &unsaid {
            let said = (settled.is_some(), None, settled.unwrap_or("The result of their last payment there is not confirmed."));
            say_last(tx, at, payer, said, &caller.actor()).await?;
        }
        if let Some(bills) = body.bills_by_itself.filter(|_| now.what == "club") {
            let choice = DecideByItself { bills: Some(bills), day: None, hour: None, limit_percent: None };
            by_itself::decide(tx, about.club()?, &choice, &caller.actor()).await?;
        }
        noted(
            tx,
            &caller.actor(),
            "move.off_billing_confirmed",
            id,
            None,
            None,
            Some(
                json!({ "turn": at, "payers": listed.len(), "import": compared.id, "made_at": compared.taken_at, "reason": settled, "said_for": unsaid.len() }),
            ),
        )
        .await?;
        event(tx, &caller.actor(), "move.off_billing_confirmed", ("move", id), 1, json!({ "turn": at, "club_id": about.club_id })).await?;
    }
    let answer = Answer::new(StatusCode::OK, 1, &turn(tx, id, at).await?)?;
    change.finish(&app, answer).await
}

/// The export that was compared, when it was made after somebody said that all of these payers are off there.
async fn made_since(
    db: &mut PgConnection,
    about: &MoveRow,
    turn: &Turn,
    listed: &[OffPayer],
    made_at: Option<DateTime<Utc>>,
) -> Result<payers::ComparedImport> {
    let Some(off_at) = turn.off_at else {
        return Err(Error::conflict("Say first that your current system bills none of them any more. Then bring one more complete export, made after that."));
    };
    let said: Vec<Uuid> = sqlx::query_scalar("SELECT unnest(off_payers) FROM platform.move_turn WHERE id = $1").bind(turn.id).fetch_all(&mut *db).await?;
    let new: Vec<&str> = listed.iter().filter(|p| !said.contains(&p.id)).map(|p| p.name.as_str()).collect();
    if !new.is_empty() {
        let shown = new.iter().take(3).copied().collect::<Vec<_>>().join(", ");
        let more = if new.len() > 3 { format!(" and {} more", new.len() - 3) } else { String::new() };
        return Err(Error::conflict(format!("New on the list since you said that all are off: {shown}{more}. Take them off there too, and say it again.")));
    }
    payers::read_after(db, about, off_at, made_at).await
}

/// What one payer pays of a bill.
#[derive(Debug, Serialize, ToSchema)]
pub struct BillPart {
    /// The person or the company.
    pub id: Uuid,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    pub payer: String,
    pub amount_minor: i64,
}

/// A bill that has fallen due and that neither system is known to have made, or one that the last import says was made there.
#[derive(Debug, Serialize, ToSchema)]
pub struct Unbilled {
    pub membership_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: String,
    pub plan: String,
    /// The first and last day Harbor knows no bill for.
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// The whole amount, whoever pays it.
    pub amount_minor: i64,
    /// Everyone who pays a part of it. The parts come to the whole.
    pub parts: Vec<BillPart>,
    pub currency: String,
    /// It reaches back further than Harbor bills by itself, so somebody has to bill the older days by hand.
    pub gap: bool,
    /// The last day that was billed there by the last complete import, when it is one of these or later. An answer from
    /// before that import does not count then.
    pub there: Option<NaiveDate>,
    /// Why Harbor bills it, once somebody has said so.
    pub reason: Option<String>,
    pub reason_by: Option<String>,
}

async fn unbilled(db: &mut PgConnection, about: &MoveRow, turn: &Turn) -> Result<Vec<Unbilled>> {
    let club = about.club()?;
    let held: Vec<(Uuid, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT m.id, p.id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name') FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
         JOIN catalog.plan c ON c.id = m.plan_id WHERE m.club_id = $1 AND c.billing_cadence <> 'once'
           AND EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = p.id AND h.club_id = $1 AND h.ended_at IS NULL AND ($2 <> 'people' OR h.turn_id = $3)) = ($2 = 'people')",
    )
    .bind(club)
    .bind(&turn.what)
    .bind(turn.id)
    .fetch_all(&mut *db)
    .await?;
    let payers: HashMap<Uuid, (Option<Uuid>, String)> = held.into_iter().map(|(m, p, name)| (m, (p, name))).collect();
    let said: HashMap<String, (String, Option<String>, DateTime<Utc>)> = sqlx::query_as::<_, (String, String, Option<String>, DateTime<Utc>)>(
        "SELECT key, reason, actor ->> 'name', created_at FROM platform.move_reason WHERE move_id = $1 AND about = 'due' AND ended_at IS NULL",
    )
    .bind(about.id)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .map(|(k, r, by, at)| (k, (r, by, at)))
    .collect();
    let mut out: Vec<Unbilled> = Vec::new();
    let ids: Vec<Uuid> = payers.keys().copied().collect();
    let mut owed = joins::owed_now(db, club, &ids).await?;
    let (loaded_at, there) = match turn.confirmed_at {
        None => payers::billed_there(db, about, &ids).await?,
        Some(_) => Default::default(),
    };
    owed.extend(joins::owed_ahead(db, club, &there).await?);
    let mut parts: HashMap<Uuid, Vec<BillPart>> = HashMap::new();
    for p in joins::parts(db, club, &owed, Before::Bills(&[])).await?.into_iter().filter(|p| p.minor != 0) {
        parts.entry(p.membership).or_default().push(BillPart { id: p.payer, person_id: p.person, payer: p.name, amount_minor: p.minor });
    }
    for o in owed {
        if let Some(same) = out.iter_mut().find(|u| u.membership_id == o.membership_id) {
            same.to = same.to.max(o.to);
            continue;
        }
        let Some((person_id, payer)) = payers.get(&o.membership_id).cloned() else { continue };
        let there = there.get(&o.membership_id).copied().filter(|t| *t >= o.from);
        let reason = said.get(&due_key(o.membership_id, o.from)).filter(|r| there.is_none() || loaded_at.is_none_or(|loaded| r.2 > loaded)).cloned();
        let mut parts = parts.remove(&o.membership_id).unwrap_or_default();
        parts.sort_by_key(|p| (p.person_id != person_id, p.payer.to_lowercase(), p.id));
        out.push(Unbilled {
            amount_minor: parts.iter().map(|p| p.amount_minor).sum(),
            parts,
            membership_id: o.membership_id,
            person_id,
            payer,
            plan: o.plan,
            from: o.from,
            to: o.to,
            currency: o.lines.first().map(|l| l.currency.clone()).unwrap_or_default(),
            gap: o.gap,
            there,
            reason_by: reason.as_ref().and_then(|r| r.1.clone()),
            reason: reason.map(|r| r.0),
        });
    }
    out.retain(|u| u.amount_minor > 0);
    // One that is paid by the year, or costs nothing just now, has no bill that fell due. What was billed for it has to be said all the same.
    for u in joins::unsaid(db, club, Some(&payers.keys().copied().collect::<Vec<_>>())).await? {
        if out.iter().any(|o| o.membership_id == u.membership_id) {
            continue;
        }
        let Some((person_id, payer)) = payers.get(&u.membership_id).cloned() else { continue };
        let reason = said.get(&due_key(u.membership_id, u.from)).cloned();
        out.push(Unbilled {
            membership_id: u.membership_id,
            person_id,
            payer,
            plan: u.plan,
            from: u.from,
            to: u.to,
            amount_minor: u.amount_minor,
            parts: Vec::new(),
            currency: u.currency,
            gap: false,
            there: None,
            reason_by: reason.as_ref().and_then(|r| r.1.clone()),
            reason: reason.map(|r| r.0),
        });
    }
    out.sort_by_key(|u| (u.reason.is_some(), u.payer.to_lowercase(), u.membership_id));
    Ok(out)
}

/// How many bills fell due that nobody has answered for, at the whole club.
pub(crate) async fn unanswered(db: &mut PgConnection, about: &MoveRow) -> Result<usize> {
    let turns: Vec<Turn> =
        sqlx::query_as(crate::db::fixed(format!("{TURN} WHERE t.move_id = $1 AND t.state = 'switched' AND NOT t.rehearsal AND t.what <> 'classes'")))
            .bind(about.id)
            .fetch_all(&mut *db)
            .await?;
    let mut open = 0;
    for turn in &turns {
        open += unbilled(db, about, turn).await?.iter().filter(|u| u.reason.is_none()).count();
    }
    Ok(open)
}

fn due_key(membership: Uuid, from: NaiveDate) -> String {
    format!("{membership} {from}")
}

/// Bills that fell due around the switch, which neither system is known to have made.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/unbilled", operation_id = "listUnbilled", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, body = [Unbilled])))]
pub async fn unbilled_now(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Json<Vec<Unbilled>>> {
    let mut db = crate::db::one_moment(&app.pool).await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = turn(&mut db, id, at).await?;
    Ok(Json(if at.what == "classes" || at.rehearsal || !matches!(at.state.as_str(), "switched" | "closed") {
        Vec::new()
    } else {
        unbilled(&mut db, &about, &at).await?
    }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct WhoBilled {
    pub memberships: Vec<Uuid>,
    /// The last day the previous system billed. Left out when it did not bill these days and Harbor should.
    pub through: Option<NaiveDate>,
    /// When several pay one bill and it billed only some of them: their ids. The parts of the others stay open until each is billed or let go. For one membership at a time.
    #[serde(default)]
    pub only: Option<Vec<Uuid>>,
    /// What this answer rests on, such as the number of a report.
    pub reason: String,
}

/// Say who billed days that have fallen due. What the previous system billed, Harbor never bills again.
#[utoipa::path(put, path = "/v1/moves/{id}/turns/{turn}/unbilled", operation_id = "sayWhoBilled", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), request_body = WhoBilled, responses((status = 200, body = [Unbilled]), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn who_billed(
    State(app): State<App>,
    caller: Caller,
    Path((id, at)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<WhoBilled>,
) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let why = body.reason.trim();
    if why.is_empty() {
        return Err(Error::invalid("reason", "Say how you know."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/turns/{at}/unbilled"));
    let tx = &mut change.tx;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "billing.write", id).await?;
    let now = turn(tx, id, at).await?;
    if now.rehearsal || now.what == "classes" || !matches!(now.state.as_str(), "switched" | "closed") {
        return Err(Error::conflict("Harbor does not bill these people, so there is nothing to say."));
    }
    if body.only.is_some() && (body.memberships.len() != 1 || body.through.is_none()) {
        return Err(Error::invalid("only", "Say who was billed there for one membership at a time, and through which day."));
    }
    let open = unbilled(tx, &about, &now).await?;
    let today = crate::db::today(tx, Some(about.club()?)).await?;
    for membership in &body.memberships {
        let Some(due) = open.iter().find(|d| d.membership_id == *membership) else {
            return Err(Error::invalid("memberships", "One of these is not on the list any more. Read it again."));
        };
        if let Some(through) = body.through {
            if through < due.from {
                return Err(Error::invalid("through", format!("{} is billed until the day before {} already.", due.payer, due.from)));
            }
            if let Some(only) = &body.only {
                if due.from > today {
                    return Err(Error::invalid("only", "These days have not begun yet. Answer for everyone who pays, or once they have."));
                }
                if through != due.to {
                    return Err(Error::invalid(
                        "through",
                        format!("When only some of them were billed there, answer for all of these days: through {}.", due.to),
                    ));
                }
                shares::keep(tx, &about, at, (*membership, due.from, through), only, why).await?;
            }
            joins::billed_there(tx, *membership, due.from, through, about.source()?, why).await?;
        } else {
            sqlx::query("UPDATE platform.move_reason SET ended_at = now() WHERE move_id = $1 AND about = 'due' AND key = $2 AND ended_at IS NULL")
                .bind(id)
                .bind(due_key(*membership, due.from))
                .execute(&mut **tx)
                .await?;
            sqlx::query("INSERT INTO platform.move_reason (id, move_id, about, key, reason, actor) VALUES ($1, $2, 'due', $3, $4, $5)")
                .bind(Uuid::now_v7())
                .bind(id)
                .bind(due_key(*membership, due.from))
                .bind(why)
                .bind(caller.actor())
                .execute(&mut **tx)
                .await?;
        }
    }
    noted(
        tx,
        &caller.actor(),
        "move.who_billed",
        id,
        None,
        None,
        Some(json!({ "turn": at, "memberships": body.memberships, "through": body.through, "only": body.only, "reason": why })),
    )
    .await?;
    let answer = Answer::new(StatusCode::OK, 1, &unbilled(tx, &about, &now).await?)?;
    change.finish(&app, answer).await
}

/// Days Harbor billed, which the other system must not bill again after going back.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/billed", operation_id = "listBilledByHarbor", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, body = [joins::BilledHere])))]
pub async fn billed(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Json<Vec<joins::BilledHere>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = turn(&mut db, id, at).await?;
    Ok(Json(joins::billed_here(&mut db, about.club()?, about.source()?, &at).await?))
}

/// The same as a spreadsheet, for whoever bills there.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/billed.csv", operation_id = "billedByHarborFile", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn billed_file(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Response> {
    caller.need("billing.read")?;
    caller.proved_person()?;
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = turn(&mut db, id, at).await?;
    let rows = joins::billed_here(&mut db, about.club()?, about.source()?, &at).await?;
    handed_out(&mut db, &caller, id, "billed", Some(rows.len())).await?;
    csv_file(
        "billed-by-harbor.csv",
        &[
            "membership number",
            "member numbers",
            "members",
            "payer number",
            "payer",
            "plan",
            "from",
            "to",
            "amount",
            "currency",
            "paid",
            "whole bill",
            "paid on it",
            "written off of it",
        ],
        rows.into_iter().map(|b| {
            let amount = harbor_core::money::format(b.amount_minor, &b.currency);
            let numbers: Vec<&str> = b.members.iter().filter_map(|m| m.old_id.as_deref()).collect();
            let names: Vec<&str> = b.members.iter().map(|m| m.name.as_str()).collect();
            let whose = [b.membership_old_id.unwrap_or_default(), numbers.join("; "), names.join("; "), b.old_id.unwrap_or_default()];
            let [bill, paid, off] = [b.bill_minor, b.bill_minor.map(|_| b.paid_minor), b.bill_minor.map(|_| b.written_off_minor)]
                .map(|minor| minor.map_or(String::new(), |m| harbor_core::money::format(m, &b.currency)));
            whose.into_iter().chain([b.payer, b.plan, b.from.to_string(), b.to.to_string(), amount, b.currency, b.state, bill, paid, off]).collect()
        }),
    )
}

#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct ChangeLine {
    pub field: String,
    pub was: String,
    pub now: String,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct ChangeBack {
    pub id: Uuid,
    #[serde(skip)]
    pub turn_id: Uuid,
    pub file: String,
    pub harbor_id: Uuid,
    /// Its number in the current system. Empty while only Harbor has it.
    pub source_key: Option<String>,
    /// `added`, `changed` or `removed`.
    pub kind: String,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    /// What it was at the switch: the changed columns only.
    pub before: Value,
    pub after: Value,
    /// `open`, `entered` (an export has it now), `harbor` (that system has no place for it) or `theirs` (its own value counts).
    /// For `debts`, what a company or somebody outside the group owes on a bill of Harbor: `harbor` stays owed here, and `theirs`
    /// was given to that system, which takes it off Harbor's books.
    pub state: String,
    pub settled_by: Option<String>,
    pub version: i32,
    /// The same in words, one for each value to type in. Empty in the answer to settling it.
    #[sqlx(skip)]
    pub lines: Vec<ChangeLine>,
}

const CHANGES: &str = "SELECT c.id, c.turn_id, c.file, c.harbor_id, c.source_key, c.kind, c.person_id, p.first_name || ' ' || p.last_name AS person, c.before, c.after, c.state, c.actor ->> 'name' AS settled_by, c.version
    FROM platform.move_change c LEFT JOIN people.person p ON p.id = c.person_id WHERE c.move_id = $1";

/// What is owed on bills is about the money of a club, so it takes `billing.read`.
async fn changes_of(db: &mut PgConnection, caller: &Caller, move_id: Uuid, at: Uuid) -> Result<Vec<ChangeBack>> {
    let sql = format!("{CHANGES} AND c.turn_id = $2 ORDER BY c.state <> 'open', lower(p.last_name), lower(p.first_name), c.person_id, c.file, c.id");
    let mut all: Vec<ChangeBack> = sqlx::query_as(crate::db::fixed(sql)).bind(move_id).bind(at).fetch_all(&mut *db).await?;
    if caller.need("billing.read").is_err() {
        all.retain(|c| c.file != handback::DEBTS);
    }
    let values = all.iter().flat_map(|c| [&c.before, &c.after]).filter_map(Value::as_object).flat_map(|m| m.values());
    let ids: Vec<Uuid> = values.filter_map(|v| v.as_str()?.parse().ok()).collect();
    let names = classes::names(db, &ids).await?;
    for c in &mut all {
        c.lines = lines(c, &names);
    }
    Ok(all)
}

/// What changed in Harbor between the switch and going back. The bills somebody owes are left out without `billing.read`.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/changes", operation_id = "listChangesBack", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, body = [ChangeBack])))]
pub async fn changes(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Json<Vec<ChangeBack>>> {
    let mut db = app.pool.acquire().await?;
    one(&mut db, &caller, "people.read", id).await?;
    turn(&mut db, id, at).await?;
    Ok(Json(changes_of(&mut db, &caller, id, at).await?))
}

fn shown(row: &Value, column: &str) -> String {
    let text = match row.get(column) {
        None | Some(Value::Null) => return String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    };
    match row.get("currency").and_then(Value::as_str).zip(text.parse::<i64>().ok()) {
        Some((currency, minor)) if column == "amount" => harbor_core::money::format(minor, currency),
        _ => text,
    }
}

/// The changed values in words: names for ids, and amounts in their currency.
fn lines(c: &ChangeBack, names: &HashMap<String, String>) -> Vec<ChangeLine> {
    let row = if c.kind == "removed" { &c.before } else { &c.after };
    let fields = if c.kind == "changed" { &c.before } else { row }.as_object();
    // A changed amount is written in the currency of its row, which did not change itself.
    let mut was = c.before.clone();
    if let (Some(was), Some(currency)) = (was.as_object_mut(), c.after.get("currency")) {
        was.entry("currency").or_insert_with(|| currency.clone());
    }
    let say = |text: String| names.get(&text).cloned().unwrap_or(text);
    let mut out = Vec::new();
    for name in fields.into_iter().flat_map(|m| m.keys()).filter(|k| !matches!(k.as_str(), "id" | "again")) {
        let was = if c.kind == "added" { String::new() } else { say(shown(&was, name)) };
        let now = if c.kind == "removed" { String::new() } else { say(shown(&c.after, name)) };
        if was != now {
            out.push(ChangeLine { field: name.strip_suffix("_id").unwrap_or(name).replace('_', " "), was, now });
        }
    }
    out
}

/// One line for each changed value, to type into the current system by hand.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/changes.csv", operation_id = "changesBackList", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn changes_list(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Response> {
    caller.need("people.read")?;
    caller.proved_person()?;
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "people.read", id).await?;
    turn(&mut db, id, at).await?;
    let numbers: HashMap<Uuid, String> = sqlx::query_as("SELECT target_id, source_key FROM platform.import_record WHERE source = $1 AND file = 'people'")
        .bind(&about.source)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
    let mut all = changes_of(&mut db, &caller, id, at).await?;
    // What stays owed to Harbor must not be typed in there as well.
    all.retain(|c| c.file != handback::DEBTS || c.state == "theirs");
    handed_out(&mut db, &caller, id, "changes", Some(all.iter().map(|c| c.lines.len()).sum())).await?;
    let rows = all.iter().flat_map(|c| {
        let number = c.person_id.and_then(|p| numbers.get(&p).cloned()).unwrap_or_default();
        c.lines.iter().map(move |l| {
            let person = c.person.clone().unwrap_or_default();
            vec![number.clone(), person, c.file.replace('_', " "), c.kind.clone(), l.field.clone(), l.was.clone(), l.now.clone(), c.state.clone()]
        })
    });
    csv_file("changed-in-harbor.csv", &["number", "name", "kind", "what happened", "field", "was", "now", "state"], rows)
}

/// The changed rows in the import format, for a system that can load it.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/changes.zip", operation_id = "changesBackFile", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, content_type = "application/zip", body = Vec<u8>)))]
pub async fn changes_file(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Response> {
    caller.may_take_all()?;
    caller.proved_person()?;
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "export.read", id).await?;
    turn(&mut db, id, at).await?;
    let folder = handback::folder(&mut db, at, about.source()?).await?;
    let zip = zip_up(&folder)?;
    handed_out(&mut db, &caller, id, "changed files", None).await?;
    Ok(([(header::CONTENT_TYPE, "application/zip"), (header::CONTENT_DISPOSITION, "attachment; filename=\"changed-in-harbor.zip\"")], zip).into_response())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SettleBack {
    /// `open`, `harbor`, `theirs`, or `entered` for a class, a booking or a change to a membership, which few systems export.
    pub state: String,
    /// The number the current system gave to something that was added in Harbor.
    pub source_key: Option<String>,
}

/// Takes a bill off the books here, because the current system collects it from now on.
async fn collected_there(tx: &mut PgConnection, caller: &Caller, about: &MoveRow, change: &ChangeBack) -> Result<()> {
    let invoice = change.harbor_id;
    let account: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.invoice WHERE id = $1").bind(invoice).fetch_one(&mut *tx).await?;
    let payer = invoices::hold(tx, account).await?;
    if payments::began(tx, account).await? {
        return Err(Error::conflict("Harbor charges them again. Keep it in Harbor."));
    }
    let (open, on_its_way): (i64, bool) = sqlx::query_as(
        "SELECT open_minor, EXISTS (SELECT 1 FROM billing.payment WHERE account_id = $2 AND state IN ('sent', 'unknown', 'pending')) FROM billing.invoice_standing WHERE id = $1",
    )
    .bind(invoice)
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    if on_its_way {
        return Err(Error::conflict("A payment from them is still on its way. Wait for its answer first."));
    }
    let listed = change.after["amount"].as_i64().unwrap_or_default();
    if open < listed {
        let left = harbor_core::money::format(open.max(0), &payer.currency);
        return Err(Error::conflict(format!("Some of it was paid to Harbor since, and {left} {} is left. Keep it in Harbor.", payer.currency)));
    }
    let club = settings::club(tx, about.club()?).await?;
    invoices::limit(caller, &club, listed)?;
    let why = "Collected by the system that bills this club again";
    invoices::credit_note(tx, &club, &payer, invoice, listed, why, &caller.actor()).await?;
    debts::look(tx, &club, payer.id).await
}

/// Deal with a change. Harbor marks it entered by itself once an export from the current system has it.
#[utoipa::path(put, path = "/v1/moves/{id}/changes/{change}", operation_id = "settleChangeBack", tag = "Moving data", params(("id" = Uuid, Path), ("change" = Uuid, Path)), request_body = SettleBack, responses((status = 200, body = ChangeBack), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>, headers: HeaderMap, body: Sent<SettleBack>) -> Result<Answer> {
    caller.need("people.write")?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/changes/{at}"));
    let tx = &mut change.tx;
    alone(tx, true).await?;
    let about = hold(tx, &caller, "people.write", id).await?;
    let source = about.source()?;
    no_load(tx, source).await?;
    let sql = format!("{CHANGES} AND c.id = $2 FOR UPDATE OF c");
    let read = || sqlx::query_as::<_, ChangeBack>(crate::db::fixed(sql.clone())).bind(id).bind(at);
    let before = read().fetch_optional(&mut **tx).await?.ok_or_else(|| Error::not_found("change"))?;
    if expected_version(&headers)? != before.version {
        return Err(Error::stale());
    }
    let debt = before.file == handback::DEBTS;
    if debt {
        caller.need("billing.write")?;
        caller.proved_person()?;
        if before.state == "theirs" {
            return Err(Error::conflict("This was given to your current system already."));
        }
        if !matches!(body.state.as_str(), "open" | "harbor" | "theirs") || body.source_key.is_some() {
            return Err(Error::invalid("state", "Say harbor when it stays owed to Harbor, or theirs when your current system collects it."));
        }
        if body.state == "theirs" {
            collected_there(tx, &caller, &about, &before).await?;
        }
    }
    let no_row = debt || before.file == handback::MEMBERSHIP_CHANGES;
    // No export has a file for these.
    let by_hand = before.file.starts_with("class_") || no_row;
    match body.state.as_str() {
        "open" | "harbor" | "theirs" => {}
        "entered" if by_hand => {}
        "entered" => return Err(Error::invalid("state", "Harbor marks this entered itself, once an export from your current system has it.")),
        _ => return Err(Error::invalid("state", "Say open, harbor or theirs.")),
    }
    let key = body.source_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    if let Some(key) = key.filter(|k| before.source_key.as_deref() != Some(k)) {
        if before.source_key.is_some() || before.kind != "added" || no_row {
            return Err(Error::invalid("source_key", "Only something that was added in Harbor needs its number."));
        }
        let batch: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE source = $1 AND state = 'done' ORDER BY finished_at DESC LIMIT 1")
                .bind(source)
                .fetch_optional(&mut **tx)
                .await?;
        let batch = batch.ok_or_else(|| Error::conflict("Nothing was imported from this system yet."))?;
        handback::pair(tx, source, &before.file, key, before.harbor_id, batch).await?;
    }
    let only_here = before.kind == "added" && before.source_key.is_none() && !no_row;
    if only_here && before.state == "theirs" && (key.is_some() || body.state != "theirs") {
        return Err(Error::conflict("This was taken out of Harbor. Add it in your current system, and the next export brings it."));
    }
    if only_here && before.state != "theirs" && body.state == "theirs" && key.is_none() {
        about.preparing()?;
        handback::take_out(tx, before.turn_id, about.club()?, &before.file, before.harbor_id, &caller.actor()).await?;
    }
    sqlx::query("UPDATE platform.move_change SET state = $2, source_key = coalesce($3, source_key), actor = $4, settled_at = CASE WHEN $2 <> 'open' THEN now() END, version = version + 1 WHERE id = $1")
        .bind(at)
        .bind(&body.state)
        .bind(key)
        .bind(caller.actor())
        .execute(&mut **tx)
        .await?;
    noted(
        tx,
        &caller.actor(),
        "move.change_settled",
        id,
        before.person_id,
        Some(json!({ "state": before.state })),
        Some(json!({ "change": at, "state": body.state })),
    )
    .await?;
    let now = read().fetch_one(&mut **tx).await?;
    let answer = Answer::new(StatusCode::OK, now.version, &now)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, ToSchema)]
pub struct ClassPart {
    pub part: String,
    pub before: String,
    pub after: String,
}

#[derive(Serialize, ToSchema)]
pub struct Classes {
    /// Every type of class with a time ahead, and who runs it.
    pub kinds: Vec<joins::ClassKind>,
    /// Who writes each part of a class, before Harbor takes over and after.
    pub parts: Vec<ClassPart>,
}

/// Who runs each type of class, and what comes along when Harbor takes it over.
#[utoipa::path(get, path = "/v1/moves/{id}/classes", operation_id = "listMoveClasses", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Classes)))]
pub async fn classes(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Classes>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "schedule.read", id).await?;
    let kinds = joins::classes(&mut db, about.club()?, about.source.as_deref()).await?;
    let parts = CLASS_PARTS.iter().map(|(part, before, after)| ClassPart { part: (*part).into(), before: (*before).into(), after: (*after).into() }).collect();
    Ok(Json(Classes { kinds, parts }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Incoming {
    pub id: Uuid,
    pub file: String,
    pub source_key: String,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub values: Value,
    pub first_at: DateTime<Utc>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct IncomingFind {
    /// Up to 500.
    pub limit: Option<i64>,
}

/// Changes that came from the previous system for what Harbor runs. They were not applied.
#[utoipa::path(get, path = "/v1/moves/{id}/incoming", operation_id = "listIncomingChanges", tag = "Moving data", params(("id" = Uuid, Path), IncomingFind), responses((status = 200, body = [Incoming])))]
pub async fn incoming(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<IncomingFind>) -> Result<Json<Vec<Incoming>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "people.read", id).await?;
    let rows = sqlx::query_as(
        "SELECT i.id, i.file, i.source_key, i.person_id, p.first_name || ' ' || p.last_name AS person, i.values, i.first_at FROM platform.incoming_change i
         LEFT JOIN people.person p ON p.id = i.person_id WHERE i.settled_at IS NULL AND i.source = $1 AND (i.club_id = $2 OR p.home_club_id = $2) ORDER BY i.first_at DESC, i.id LIMIT $3",
    )
    .bind(&about.source)
    .bind(about.club_id)
    .bind(q.limit.unwrap_or(100).clamp(1, 500))
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(rows))
}

/// Say that you read a change and did in Harbor what was needed.
#[utoipa::path(post, path = "/v1/moves/{id}/incoming/{change}/settle", operation_id = "settleIncomingChange", tag = "Moving data", params(("id" = Uuid, Path), ("change" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn settle_incoming(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    let about = hold(&mut tx, &caller, "people.write", id).await?;
    let done = sqlx::query(
        "UPDATE platform.incoming_change SET settled_at = coalesce(settled_at, now()), settled_by = coalesce(settled_by, $4) WHERE id = $1 AND source = $2
         AND (club_id = $3 OR person_id IN (SELECT id FROM people.person WHERE home_club_id = $3))",
    )
    .bind(at)
    .bind(&about.source)
    .bind(about.club_id)
    .bind(caller.actor())
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::not_found("change"));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
