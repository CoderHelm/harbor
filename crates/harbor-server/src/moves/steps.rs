//! What is done, what is next and what is in the way, read from Harbor's own data.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use harbor_core::moving::STEPS;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, Row as _};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{MoveRow, asks_now, balances, feeds, hold, joins, noted, one, payers, proof, shares};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, begin_change, event};
use crate::content::new_member_prices_step;
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::Reconcile;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct InTheWay {
    pub message: String,
    /// Where to deal with it: the key of a step.
    pub step: String,
    /// The import to open, when it is dealt with there.
    pub import_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StepNow {
    pub key: String,
    pub title: String,
    pub todo: String,
    pub who: String,
    /// What shows that it is done.
    pub proof: String,
    /// `done`, `doing`, `waiting`, or `wrong` when Harbor has seen a fault in it that somebody has to deal with. A step that was done can become `wrong` with a newer file.
    pub state: String,
    /// What Harbor sees now.
    pub evidence: String,
    pub in_the_way: Vec<InTheWay>,
    /// What to know before this step. None of it stops you.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Gate {
    /// `data`, `billing`, `payments`, `staff` or `back`.
    pub key: String,
    pub title: String,
    pub passed: bool,
    pub evidence: String,
    /// Somebody with the right let the club switch without it, and why.
    pub passed_over: Option<String>,
    pub passed_over_by: Option<String>,
}

const GATES: &[(&str, &str)] =
    &[("data", "Data comparison"), ("billing", "Billing comparison"), ("payments", "Payment methods"), ("staff", "Desk staff ready"), ("back", "Rehearsal")];

/// Rows refused for the same reason that hold up a club.
#[derive(Debug, Serialize, ToSchema)]
pub struct Refused {
    /// Send it back with a reason.
    pub key: String,
    pub file: String,
    pub column: Option<String>,
    /// Without the values of single rows, which are in `values`.
    pub message: String,
    pub rows: i64,
    /// Rows whose club cannot be told. They hold up every club that moves from the same system.
    pub everywhere: i64,
    /// Some of the lines, to find them in the file.
    pub lines: Vec<i64>,
    /// Some of the values that are wrong, when the rows differ. Empty for a key.
    pub values: Vec<String>,
    pub reason: Option<String>,
    pub reason_by: Option<String>,
    /// The sentences in this group, about rows of the club and about rows of no club that can be told.
    #[serde(skip)]
    pub(crate) said: (Vec<String>, Vec<String>),
    /// The reason is from before reasons were kept by club, and counts for its sentence at every club.
    #[serde(skip)]
    pub(crate) for_all: bool,
}

/// A sentence and its column. A file can carry the day in its name, so the name is not part of it.
fn mark(column: Option<&str>, message: &str) -> String {
    hex::encode(&Sha256::digest(format!("{}\n{message}", column.unwrap_or_default()))[..12])
}

/// A reason somebody gave, and what it was given for.
#[derive(FromRow)]
struct Given {
    key: String,
    reason: String,
    actor: Value,
    seen: Option<Vec<String>>,
    seen_everywhere: Option<Vec<String>>,
    own: bool,
}

impl Given {
    /// Whether it counts for a sentence. What was said of one club says nothing of another one.
    fn covers(&self, sentence: &String, everywhere: bool) -> bool {
        let has = |list: &Vec<String>| list.binary_search(sentence).is_ok();
        match (&self.seen, &self.seen_everywhere) {
            (Some(seen), Some(all)) => (everywhere || self.own) && has(all) || !everywhere && self.own && has(seen),
            _ => self.key == *sentence,
        }
    }
}

/// What was refused and holds up this club: rows about it, and rows whose club cannot be told. Without the rows of
/// `apart` and the balances, which are answered one by one.
pub(crate) async fn refused_groups(db: &mut PgConnection, about: &MoveRow, apart: &[payers::PayersApart]) -> Result<Vec<Refused>> {
    let (files, lines): (Vec<&str>, Vec<i64>) = apart.iter().flat_map(|a| &a.rows).map(|r| (r.file.as_str(), r.line as i64)).unzip();
    #[derive(FromRow)]
    struct Line {
        file: String,
        column: Option<String>,
        message: String,
        kind: Option<String>,
        value: Option<String>,
        everywhere: bool,
        rows: i64,
        lines: Vec<i64>,
    }
    let found: Vec<Line> = sqlx::query_as(
        // A person who is refused takes the phone number on the same line along. That is one thing to look at, and the first problem is the cause.
        "WITH p AS (SELECT DISTINCT ON (coalesce(their_file, file), coalesce(their_line, line, -id)) * FROM platform.import_problem
             WHERE severity = 'refused' AND file <> 'balances' AND batch_id = (SELECT id FROM platform.import_batch WHERE source = $1 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1)
                AND NOT EXISTS (SELECT 1 FROM unnest($3::text[], $4::bigint[]) a(file, line) WHERE a.file = coalesce(import_problem.their_file, import_problem.file) AND a.line = coalesce(import_problem.their_line, import_problem.line))
             ORDER BY coalesce(their_file, file), coalesce(their_line, line, -id), id),
           k AS MATERIALIZED (SELECT keys, platform.clubs_of($1, keys) AS clubs FROM (SELECT DISTINCT coalesce(club_keys, '{}') AS keys FROM p) d)
         SELECT coalesce(their_file, file) AS file, column_name AS \"column\", message, kind, value, k.clubs IS NULL AS everywhere, count(*) AS rows,
           coalesce((array_agg(coalesce(their_line, line) ORDER BY line) FILTER (WHERE line IS NOT NULL))[1:10], '{}') AS lines
         FROM p JOIN k ON k.keys = coalesce(p.club_keys, '{}')
         WHERE $2::uuid IS NULL OR k.clubs IS NULL OR $2 = ANY(k.clubs)
         GROUP BY 1, 2, 3, 4, 5, 6 ORDER BY 7 DESC, 1, 3, 6",
    )
    .bind(&about.source)
    .bind(about.club_id)
    .bind(files)
    .bind(lines)
    .fetch_all(&mut *db)
    .await?;
    let mut given: Vec<Given> = sqlx::query_as(
        "SELECT r.key, r.reason, r.actor, r.seen, r.seen_everywhere, m.id = $1 AS own FROM platform.move_reason r JOIN platform.move m ON m.id = r.move_id
         WHERE r.about = 'refused' AND r.ended_at IS NULL AND (m.id = $1 OR m.source = $2) ORDER BY m.id = $1 DESC, r.created_at DESC",
    )
    .bind(about.id)
    .bind(&about.source)
    .fetch_all(&mut *db)
    .await?;
    // There can be thousands of sentences on both sides.
    given.iter_mut().flat_map(|g| g.seen.iter_mut().chain(&mut g.seen_everywhere)).for_each(|list| list.sort_unstable());
    let mut groups: Vec<Refused> = Vec::new();
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    for l in found {
        let sentence = mark(l.column.as_deref(), &l.message);
        let reason = given.iter().find(|g| g.covers(&sentence, l.everywhere));
        let message = l.kind.unwrap_or(l.message);
        let key = reason.map_or_else(|| mark(l.column.as_deref(), &message), |g| g.key.clone());
        let n = *at.entry((l.file.clone(), key.clone())).or_insert_with(|| {
            groups.push(Refused {
                key,
                file: l.file,
                column: l.column,
                message,
                rows: 0,
                everywhere: 0,
                lines: Vec::new(),
                values: Vec::new(),
                reason: reason.map(|g| g.reason.clone()),
                reason_by: reason.map(|g| g.actor["name"].as_str().unwrap_or("Harbor").into()),
                said: Default::default(),
                for_all: reason.is_some_and(|g| g.seen.is_none()),
            });
            groups.len() - 1
        });
        let g = &mut groups[n];
        g.rows += l.rows;
        g.lines.extend(l.lines);
        g.values.extend(l.value);
        if l.everywhere {
            g.everywhere += l.rows;
            g.said.1.push(sentence);
        } else {
            g.said.0.push(sentence);
        }
    }
    for g in &mut groups {
        g.lines.sort_unstable();
        g.lines.truncate(10);
        g.values.sort_unstable();
        g.values.dedup();
        g.values.truncate(10);
    }
    groups.sort_by(|a, b| b.rows.cmp(&a.rows).then_with(|| (&a.file, &a.message).cmp(&(&b.file, &b.message))));
    Ok(groups)
}

struct Found {
    done: bool,
    /// A fault that Harbor has seen, and not only something still to do.
    wrong: bool,
    evidence: String,
    way: Vec<InTheWay>,
    warnings: Vec<String>,
}

fn found(done: bool, evidence: impl Into<String>) -> Found {
    Found { done, wrong: false, evidence: evidence.into(), way: Vec::new(), warnings: Vec::new() }
}

fn way(found: &mut Found, step: &str, message: impl Into<String>) {
    found.way.push(InTheWay { message: message.into(), step: step.into(), import_id: None });
}

fn count(n: i64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// The first five names, and how many more.
fn named(mut names: Vec<String>) -> String {
    names.dedup();
    let more = if names.len() > 5 { format!(" and {} more", names.len() - 5) } else { String::new() };
    names.truncate(5);
    names.join(", ") + &more
}

/// The money of this club agrees, and no row of the files is missing without a word. Such a row is
/// lost in Harbor and not wrong in the files, so it holds up every club.
fn agrees(proof: &Reconcile, club: &str) -> bool {
    proof.files.iter().all(|f| f.unaccounted == 0) && proof.money.iter().filter(|m| m.club == club).all(|m| m.files_minor == m.harbor_minor)
}

pub async fn now(db: &mut PgConnection, about: &MoveRow) -> Result<(Vec<StepNow>, Vec<Gate>)> {
    let mut steps: Vec<Found> = Vec::new();

    let asks = asks_now(db, about).await?;
    let wanted: Vec<&str> = asks.iter().filter(|a| a.needed && !matches!(a.state.as_str(), "here" | "none")).map(|a| a.label.as_str()).collect();
    let here = asks.iter().filter(|a| a.state == "here").count();
    let optional = asks.iter().filter(|a| !a.needed && !matches!(a.state.as_str(), "here" | "none")).count() as i64;
    let mut collect = found(
        wanted.is_empty(),
        match (here, wanted.len(), optional) {
            (0, 1.., _) => "Nothing has come in yet.".into(),
            (_, 0, 0) => "Everything needed is here.".into(),
            (_, 0, n) => format!("Everything needed is here. {} missing.", count(n, "optional kind is", "optional kinds are")),
            (_, n, _) => format!("{here} of {} kinds of data are here. {} missing.", asks.len(), count(n as i64, "needed one is", "needed ones are")),
        },
    );
    if !wanted.is_empty() {
        way(&mut collect, "collect", format!("Still needed: {}.", wanted.join(", ")));
    }
    steps.push(collect);

    let latest = sqlx::query(
        "SELECT id, name, state, failure, reconcile FROM platform.import_batch WHERE source = $1 AND state <> 'receiving' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&about.source)
    .fetch_optional(&mut *db)
    .await?;
    let state = latest.as_ref().map(|r| r.get::<String, _>("state")).unwrap_or_default();
    let mut matched = match state.as_str() {
        "" => found(false, "No file was sent yet."),
        "mapping" => found(false, "Harbor has questions about the columns of the latest files."),
        "checking" => found(false, "Harbor is reading the latest files."),
        "failed" => found(false, "The latest files could not be read."),
        _ => found(true, "Every column of the latest files is matched."),
    };
    if state == "failed" {
        way(&mut matched, "match", latest.as_ref().and_then(|r| r.get::<Option<String>, _>("failure")).unwrap_or_default());
    } else if state == "mapping" {
        way(&mut matched, "match", "Say what the open columns are.");
    }
    steps.push(matched);

    let apart = payers::all(db, about, None).await?;
    let nobody = apart.iter().filter(|a| a.nobody_pays() && a.reason.is_none()).count() as i64;
    let refused = refused_groups(db, about, &apart).await?;
    let lost = balances::waits(db, about, None).await?;
    let decide = if lost.is_some() { balances::where_to_decide(db, about.source.as_deref()).await? } else { None };
    let open: Vec<&Refused> = refused.iter().filter(|r| r.reason.is_none()).collect();
    let last = sqlx::query(
        "SELECT reconcile, more_refused FROM platform.import_batch WHERE source = $1 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(&about.source)
    .fetch_optional(&mut *db)
    .await?;
    // Files that were loaded before make this a step that was done.
    steps[1].wrong = last.is_some() && matches!(state.as_str(), "failed" | "mapping");
    let more = last.as_ref().is_some_and(|r| r.get("more_refused"));
    let mut check = match (&last, open.len()) {
        (None, _) => found(false, "Nothing was loaded yet."),
        _ if more => found(false, "More rows were refused than Harbor lists."),
        (_, 0) if nobody > 0 => found(false, format!("{} would not be billed by either system.", count(nobody, "membership", "memberships"))),
        (_, 0) if lost.is_some() => found(false, "Balances did not come in."),
        (_, 0) if refused.is_empty() => found(true, "No row was refused."),
        (_, 0) => found(true, format!("{} refused, each with a reason.", count(refused.iter().map(|r| r.rows).sum(), "row was", "rows were"))),
        (_, n) => found(
            false,
            format!(
                "{} refused for {}.",
                count(open.iter().map(|r| r.rows).sum(), "row was", "rows were"),
                count(n as i64, "reason not reviewed", "reasons not reviewed")
            ),
        ),
    };
    if nobody > 0 && last.is_some() {
        way(&mut check, "switch", format!("{} would not be billed by either system. Look at each under Switch.", count(nobody, "membership", "memberships")));
    }
    if let Some(why) = lost.as_ref().filter(|_| last.is_some()) {
        way(&mut check, "balances", why.clone());
        if let Some(w) = check.way.last_mut() {
            w.import_id = decide;
        }
    }
    for r in open.iter().take(3) {
        way(&mut check, "check", format!("{}: {} ({}).", r.file, r.message.trim_end_matches('.'), count(r.rows, "row", "rows")));
    }
    for s in payers::skipped(db, about.source.as_deref()).await?.iter().take(5) {
        check.evidence += &format!(" {}", s.in_words());
    }
    let everywhere: i64 = open.iter().map(|r| r.everywhere).sum();
    if everywhere > 0 {
        way(
            &mut check,
            "check",
            format!(
                "Harbor cannot tell the club of {}, so every club of this system waits. If the files were loaded before Harbor was updated, load them again.",
                count(everywhere, "row", "rows")
            ),
        );
    }
    if more {
        way(&mut check, "check", "Correct the rows that are listed and load the files again. The others are listed then.");
    }
    let check_done = check.done;
    check.wrong = last.is_some() && !check_done;
    steps.push(check);

    let proof: Option<Reconcile> = last.as_ref().and_then(|r| r.get::<Option<Value>, _>("reconcile")).map(serde_json::from_value).transpose()?;
    let club: Option<String> = match about.club_id {
        Some(id) => sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1").bind(id).fetch_optional(&mut *db).await?,
        None => None,
    };
    let agrees = proof.as_ref().zip(club.as_ref()).is_some_and(|(p, c)| agrees(p, c));
    let mut trial = match (&proof, &club) {
        (None, _) => found(false, "Nothing was loaded yet."),
        (_, None) => found(false, format!("No club called {} was in the files.", about.name)),
        (Some(p), _) if agrees && p.files.iter().any(|f| f.refused > 0) => {
            found(true, "Every row that came in is accounted for, and its money is the same on both sides.")
        }
        _ if agrees => found(true, "Every row is accounted for and the money is the same on both sides."),
        _ => found(false, "Harbor and the files do not agree."),
    };
    if proof.is_some() && club.is_none() {
        way(&mut trial, "trial", "Correct the name of this move, or choose its club.");
    }
    let trial_done = trial.done;
    trial.wrong = proof.is_some() && club.is_some() && !agrees;
    steps.push(trial);

    let (picked, right, wrong): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE state = 'right'), count(*) FILTER (WHERE state = 'wrong') FROM platform.move_look WHERE move_id = $1",
    )
    .bind(about.id)
    .fetch_one(&mut *db)
    .await?;
    let mut look = found(picked > 0 && right == picked, if picked == 0 { "Nobody was picked yet.".into() } else { format!("{right} of {picked} are right.") });
    look.wrong = wrong > 0;
    if wrong > 0 {
        way(&mut look, "look", format!("{} still wrong.", count(wrong, "member is", "members are")));
    }
    steps.push(look);

    steps.push(current(db, about, check_done).await?);

    let billing = proof::standing(db, about).await?;
    let mut prove = found(billing.proved, billing.evidence);
    prove.wrong = !billing.open.is_empty();
    for m in billing.open {
        way(&mut prove, "billing", m);
    }
    let unsaid = match about.club_id {
        Some(club) => joins::unanswered(db, club, about.id).await?,
        None => Vec::new(),
    };
    if !unsaid.is_empty() {
        let names = named(unsaid.iter().map(|u| u.name.clone()).collect());
        prove.evidence += &format!(
            " {} no last billed day: {names}. Harbor charges nobody here until somebody says who billed them.",
            count(unsaid.len() as i64, "membership has", "memberships have")
        );
    }
    let (billing_done, billing_evidence) = (prove.done, prove.evidence.clone());
    let endless = match about.club_id {
        Some(club) => joins::endless_freezes(db, club).await?,
        None => Vec::new(),
    };
    if !endless.is_empty() {
        prove.evidence += &format!(" Frozen with no last day, so nobody bills them until somebody ends the freeze: {}.", named(endless));
    }
    steps.push(prove);

    let sale = match about.club_id {
        Some(club) => Some(new_member_prices_step(db, Some(&[club])).await?),
        None => None,
    };
    let mut prices = match &sale {
        Some(s) if s.total == 0 => found(false, "No plan has members here yet."),
        Some(s) => found(s.done, format!("{} of {} published. Members who came along keep their own price.", s.published, s.total)),
        None => found(false, "Nothing was loaded yet."),
    };
    let no_price = sale.and_then(|s| s.warning);
    if let Some(why) = no_price.as_ref().filter(|_| !prices.done) {
        way(&mut prices, "prices", why.clone());
    }
    steps.push(prices);

    let (rehearsed, unsettled): (bool, i64) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.move_turn WHERE move_id = $1 AND rehearsal AND what = 'club' AND state = 'back'),
           (SELECT count(*) FROM platform.move_change c JOIN platform.move_turn t ON t.id = c.turn_id WHERE c.move_id = $1 AND c.state = 'open' AND t.rehearsal)",
    )
    .bind(about.id)
    .fetch_one(&mut *db)
    .await?;
    let mut rehearse = match (rehearsed, unsettled) {
        (false, _) => found(false, "No completed rehearsal."),
        (_, 0) => found(true, "A rehearsal went there and back, and every change made in it is dealt with."),
        (_, n) => found(false, format!("A rehearsal went there and back. {} not in your current system yet.", count(n, "change is", "changes are"))),
    };
    rehearse.wrong = unsettled > 0;
    if unsettled > 0 {
        way(&mut rehearse, "rehearse", "Type the changes into your current system, or mark them as only for Harbor.");
    }
    let (back_done, back_evidence) = (rehearse.done, rehearse.evidence.clone());
    steps.push(rehearse);

    let data = match (about.last_import_id, about.frozen_at) {
        _ if !trial_done => found(false, "Harbor and the files do not agree yet."),
        _ if !check_done => found(false, "Refused rows have no reason yet."),
        (Some(_), Some(_)) => found(true, "The last import is in, and it agrees with Harbor."),
        (_, None) => found(false, "The regular imports for this club still run."),
        _ => found(false, "The last import did not come in yet."),
    };
    let payers = match about.club_id {
        Some(club) => joins::payers(db, club, about.id).await?,
        None => Vec::new(),
    };
    let listed = payers.iter().filter(|p| !p.ready()).count() as i64;
    let payments = match (payers.len(), listed) {
        (0, _) => found(club.is_some() && trial_done, "Nobody here pays by the month or the year."),
        (n, 0) => found(true, format!("All {n} payers are matched with the payment provider, pay by invoice or are exempt, each by name.")),
        (n, _) => found(false, format!("{listed} of {n} payers cannot be charged yet. They are not matched with the payment provider.")),
    };
    let (staff, ready): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE s.trained_at IS NOT NULL AND EXISTS (SELECT 1 FROM platform.staff_user u WHERE lower(u.email) = lower(s.email) AND u.disabled_at IS NULL AND u.last_sign_in_at IS NOT NULL))
         FROM platform.move_staff s WHERE s.move_id = $1 AND s.ended_at IS NULL",
    )
    .bind(about.id)
    .fetch_one(&mut *db)
    .await?;
    let staff =
        if staff == 0 { found(false, "No desk staff listed.") } else { found(staff == ready, format!("{ready} of {staff} are trained and have signed in.")) };
    let passes: Vec<(String, String, Value)> =
        sqlx::query_as("SELECT gate, reason, actor FROM platform.move_pass WHERE move_id = $1 AND ended_at IS NULL").bind(about.id).fetch_all(&mut *db).await?;
    let gates: Vec<Gate> = GATES
        .iter()
        .zip([data, found(billing_done, billing_evidence), payments, staff, found(back_done, back_evidence)])
        .map(|((key, title), f)| {
            let over = passes.iter().find(|p| p.0 == *key);
            Gate {
                key: (*key).into(),
                title: (*title).into(),
                passed: f.done,
                evidence: f.evidence,
                passed_over: over.map(|p| p.1.clone()),
                passed_over_by: over.and_then(|p| p.2["name"].as_str().map(Into::into)),
            }
        })
        .collect();

    let switched = matches!(about.state.as_str(), "switched" | "closed");
    let mut switch = match about.switched_at.filter(|_| switched) {
        Some(at) => found(true, format!("Harbor runs this club since {}.", super::clock(&mut *db, about.club_id, at).await?)),
        None => found(switched, "Your current system is still in charge."),
    };
    if !switched {
        switch.warnings.extend(no_price);
        for g in gates.iter().filter(|g| !g.passed && g.passed_over.is_none()) {
            way(&mut switch, "switch", format!("{}: {}", g.title, g.evidence));
        }
        if let Some(why) = lost {
            way(&mut switch, "balances", why);
            if let Some(w) = switch.way.last_mut() {
                w.import_id = decide;
            }
        }
        if let Some(why) = shares::unsettled(db, about.source.as_deref()).await? {
            way(&mut switch, "check", why);
            if let Some(w) = switch.way.last_mut() {
                w.import_id = shares::where_to_say(db, about.source.as_deref()).await?;
            }
        } else if let Some(why) = payers::changes_since(db, about.source.as_deref(), true).await? {
            way(&mut switch, "check", why);
        } else if let Some(why) = payers::in_words(&apart) {
            way(&mut switch, "who_pays", why);
        }
    }
    steps.push(switch);
    let mut close = found(about.state == "closed", if about.state == "closed" { "The move is closed." } else { "Opens after the switch." });
    if about.state == "switched" {
        let (ways, evidence) = super::after::left(db, about).await?;
        close.evidence = evidence;
        ways.into_iter().for_each(|w| way(&mut close, "close", w));
    }
    steps.push(close);

    let mut reached = false;
    let steps = STEPS
        .iter()
        .zip(steps)
        .map(|(s, f)| {
            // Steps after the first open one can be worked on already, but only that one is called next.
            let state = if f.done {
                "done"
            } else if f.wrong && about.state != "closed" {
                "wrong"
            } else if reached {
                "waiting"
            } else {
                "doing"
            };
            reached |= !f.done;
            StepNow {
                key: s.key.into(),
                title: s.title.into(),
                todo: s.todo.into(),
                who: s.who.into(),
                proof: s.proof.into(),
                state: state.into(),
                evidence: f.evidence,
                in_the_way: f.way,
                warnings: f.warnings,
            }
        })
        .collect();
    Ok((steps, gates))
}

async fn current(db: &mut PgConnection, about: &MoveRow, explained: bool) -> Result<Found> {
    let Some(feed) = (match &about.source {
        Some(source) => feeds::fetch(db, source).await?,
        None => None,
    }) else {
        return Ok(found(false, "No regular updates are set up."));
    };
    let runs: Vec<(String, bool)> = sqlx::query_as(
        "SELECT state, held_why <> '{}' FROM platform.import_batch WHERE feed_id = $1 AND state NOT IN ('receiving', 'checking', 'loading') ORDER BY created_at DESC LIMIT 3",
    )
    .bind(feed.id)
    .fetch_all(&mut *db)
    .await?;
    let good = runs.iter().filter(|r| r.0 == "done").count();
    let old = match feed.data_from {
        Some(at) => format!("The newest data is from {}.", super::clock(db, about.club_id, at).await?),
        None => "Nothing came yet.".into(),
    };
    let mut out = found(
        good == 3 && !feed.late && !feed.full_late && feed.stopped_at.is_none() && explained,
        format!("{good} of the last three deliveries went through. {old}"),
    );
    if feed.late {
        way(
            &mut out,
            "current",
            match feed.late_why.as_deref() {
                Some("waits") => "The next delivery is overdue. One came and needs attention.",
                Some("not_checked") => "The next delivery is overdue. One came, and Harbor did not come to the end of checking or loading it.",
                _ => "The next delivery is overdue. None came.",
            },
        );
    }
    if feed.full_late {
        way(&mut out, "current", "A complete delivery is overdue, so somebody who was deleted there may still be shown.");
    }
    if feed.waiting > 0 {
        way(&mut out, "current", format!("{} for you to look at.", count(feed.waiting, "delivery waits", "deliveries wait")));
    }
    // The files of a club that is held for its switch stop on purpose.
    out.wrong = !out.way.is_empty() && about.frozen_at.is_none() && about.state == "preparing";
    if feed.stopped_at.is_some() {
        way(&mut out, "current", "Regular updates are stopped.");
    }
    Ok(out)
}

/// What was refused in the last complete import and holds up this club, grouped by reason. A row whose club cannot be told holds up every club.
#[utoipa::path(get, path = "/v1/moves/{id}/refused", operation_id = "listRefused", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [Refused])))]
pub async fn refused(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Refused>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "imports.run", id).await?;
    let apart = payers::all(&mut db, &about, None).await?;
    let mut groups = refused_groups(&mut db, &about, &apart).await?;
    // A value can be somebody's email. A key has the lines to find it in the file.
    if caller.is_key() {
        groups.iter_mut().for_each(|g| g.values.clear());
    }
    Ok(Json(groups))
}

/// Every active payer of the club, and whether Harbor can charge them after the switch.
#[utoipa::path(get, path = "/v1/moves/{id}/payers", operation_id = "listMovePayers", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [joins::PayerReady])))]
pub async fn payers(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<joins::PayerReady>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    Ok(Json(joins::payers(&mut db, about.club()?, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PassOver {
    /// At least ten letters. It stays in the activity log with your name.
    pub reason: String,
}

/// Let a club switch although this gate is not passed.
#[utoipa::path(put, path = "/v1/moves/{id}/gates/{gate}/pass", operation_id = "passGateOver", tag = "Moving data", params(("id" = Uuid, Path), ("gate" = String, Path)), request_body = PassOver, responses((status = 200, body = PassOver), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn pass(State(app): State<App>, caller: Caller, Path((id, gate)): Path<(Uuid, String)>, headers: HeaderMap, body: Sent<PassOver>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let Json(body) = body?;
    if !GATES.iter().any(|g| g.0 == gate) {
        return Err(Error::not_found("gate"));
    }
    if body.reason.trim().chars().count() < 10 {
        return Err(Error::invalid("reason", "Say why this club may switch without it, in a sentence."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/gates/{gate}/pass"));
    let tx = &mut change.tx;
    hold(tx, &caller, "settings.manage", id).await?.preparing()?;
    sqlx::query("UPDATE platform.move_pass SET ended_at = now() WHERE move_id = $1 AND gate = $2 AND ended_at IS NULL")
        .bind(id)
        .bind(&gate)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO platform.move_pass (id, move_id, gate, reason, actor) VALUES ($1, $2, $3, $4, $5)")
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(&gate)
        .bind(body.reason.trim())
        .bind(caller.actor())
        .execute(&mut **tx)
        .await?;
    noted(tx, &caller.actor(), "move.gate_passed_over", id, None, None, Some(json!({ "gate": gate, "reason": body.reason.trim() }))).await?;
    event(tx, &caller.actor(), "move.gate_passed_over", ("move", id), 1, json!({ "gate": gate })).await?;
    let answer = Answer::new(StatusCode::OK, 1, &body)?;
    change.finish(&app, answer).await
}

/// Ask for this gate again after all.
#[utoipa::path(delete, path = "/v1/moves/{id}/gates/{gate}/pass", operation_id = "keepGate", tag = "Moving data", params(("id" = Uuid, Path), ("gate" = String, Path)), responses((status = 204)))]
pub async fn unpass(State(app): State<App>, caller: Caller, Path((id, gate)): Path<(Uuid, String)>) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    hold(&mut tx, &caller, "settings.manage", id).await?.preparing()?;
    let ended = sqlx::query("UPDATE platform.move_pass SET ended_at = now() WHERE move_id = $1 AND gate = $2 AND ended_at IS NULL")
        .bind(id)
        .bind(&gate)
        .execute(&mut *tx)
        .await?;
    if ended.rows_affected() > 0 {
        noted(&mut tx, &caller.actor(), "move.gate_kept", id, None, None, Some(json!({ "gate": gate }))).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct DeskStaff {
    pub id: Uuid,
    pub name: String,
    pub email: String,
    pub trained: bool,
    pub trained_by: Option<String>,
    /// Harbor saw them sign in.
    pub signed_in: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DeskStaffChoice {
    pub name: String,
    pub email: String,
    pub trained: bool,
}

const STAFF: &str = "SELECT s.id, s.name, s.email, s.trained_at IS NOT NULL AS trained, s.trained_by ->> 'name' AS trained_by,
      EXISTS (SELECT 1 FROM platform.staff_user u WHERE lower(u.email) = lower(s.email) AND u.disabled_at IS NULL AND u.last_sign_in_at IS NOT NULL) AS signed_in
    FROM platform.move_staff s WHERE s.move_id = $1 AND s.ended_at IS NULL ORDER BY lower(s.name), s.id";

/// Who works the desk on the first day, whether they are trained, and whether they have signed in.
#[utoipa::path(get, path = "/v1/moves/{id}/staff", operation_id = "listDeskStaff", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [DeskStaff])))]
pub async fn staff(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<DeskStaff>>> {
    let mut db = app.pool.acquire().await?;
    one(&mut db, &caller, "imports.run", id).await?;
    Ok(Json(sqlx::query_as(STAFF).bind(id).fetch_all(&mut *db).await?))
}

/// Say who works the desk on the first day. Whoever is not in the list is taken off it.
#[utoipa::path(put, path = "/v1/moves/{id}/staff", operation_id = "saveDeskStaff", tag = "Moving data", params(("id" = Uuid, Path)), request_body = [DeskStaffChoice], responses((status = 200, body = [DeskStaff]), (status = 422, body = Problem)))]
pub async fn save_staff(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Vec<DeskStaffChoice>>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    if let Some(s) = body.iter().find(|s| s.name.trim().is_empty() || !s.email.contains('@')) {
        return Err(Error::invalid("email", format!("{} needs a name and the email they sign in with.", if s.name.is_empty() { "Everyone" } else { &s.name })));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/staff"));
    let tx = &mut change.tx;
    hold(tx, &caller, "imports.run", id).await?;
    let emails: Vec<String> = body.iter().map(|s| s.email.trim().to_lowercase()).collect();
    sqlx::query("UPDATE platform.move_staff SET ended_at = now() WHERE move_id = $1 AND ended_at IS NULL AND lower(email) <> ALL($2)")
        .bind(id)
        .bind(&emails)
        .execute(&mut **tx)
        .await?;
    for s in &body {
        sqlx::query(
            "INSERT INTO platform.move_staff AS m (id, move_id, name, email, trained_at, trained_by) VALUES ($1, $2, $3, $4, CASE WHEN $5 THEN now() END, CASE WHEN $5 THEN $6::jsonb END)
             ON CONFLICT (move_id, lower(email)) WHERE ended_at IS NULL DO UPDATE SET name = excluded.name,
               trained_at = CASE WHEN $5 THEN coalesce(m.trained_at, now()) END, trained_by = CASE WHEN $5 THEN coalesce(m.trained_by, $6) END",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(s.name.trim())
        .bind(s.email.trim())
        .bind(s.trained)
        .bind(caller.actor())
        .execute(&mut **tx)
        .await?;
    }
    noted(
        tx,
        &caller.actor(),
        "move.staff_listed",
        id,
        None,
        None,
        Some(json!({ "people": body.len(), "trained": body.iter().filter(|s| s.trained).count() })),
    )
    .await?;
    let now: Vec<DeskStaff> = sqlx::query_as(STAFF).bind(id).fetch_all(&mut **tx).await?;
    let answer = Answer::new(StatusCode::OK, 1, &now)?;
    change.finish(&app, answer).await
}
