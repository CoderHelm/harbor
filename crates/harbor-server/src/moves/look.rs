//! Members picked for staff to compare with the current system by eye, the awkward ones first.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{hold, one};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, expected_version};
use crate::error::{Error, Problem, Result, Sent};

/// Two of each. These are the cases that go wrong first.
const EACH: i64 = 2;

/// Kinds of members that are easy to bring over wrong, and how to find them at a club.
const KINDS: &[(&str, &str)] = &[
    (
        "In a family",
        "EXISTS (SELECT 1 FROM people.household_member h JOIN people.household_member o USING (household_id) WHERE h.person_id = p.id AND o.person_id <> p.id AND h.left_on IS NULL AND o.left_on IS NULL)",
    ),
    ("Frozen", "EXISTS (SELECT 1 FROM ms m WHERE m.person_id = p.id AND m.state = 'frozen')"),
    (
        "Owes money",
        "(SELECT sum(e.amount_minor) FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = p.id AND a.club_id = $1 AND e.ledger_code = 'receivable') > 0",
    ),
    (
        "Has a credit",
        "(SELECT sum(e.amount_minor) FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = p.id AND a.club_id = $1 AND e.ledger_code = 'receivable') < 0",
    ),
    ("A child with two payers", "(SELECT count(DISTINCT m.payer) FROM ms m WHERE m.person_id = p.id AND m.state <> 'ended' AND m.payer <> p.id) > 1"),
    (
        "Ended and came back",
        "EXISTS (SELECT 1 FROM ms a JOIN ms b USING (person_id) WHERE a.person_id = p.id AND a.state = 'ended' AND b.state <> 'ended' AND b.starts_on > a.starts_on)",
    ),
    (
        "Pays for somebody and is not a member",
        "EXISTS (SELECT 1 FROM ms m WHERE m.payer = p.id AND m.state <> 'ended') AND NOT EXISTS (SELECT 1 FROM ms m WHERE m.person_id = p.id AND m.state <> 'ended')",
    ),
    ("Has not started yet", "EXISTS (SELECT 1 FROM ms m WHERE m.person_id = p.id AND m.state = 'pending')"),
    ("Is leaving", "EXISTS (SELECT 1 FROM ms m WHERE m.person_id = p.id AND m.state = 'active' AND m.ends_on IS NOT NULL)"),
];

/// Everyone tied to the club, and every membership with who is on it and who pays.
const FROM: &str = "WITH ms AS MATERIALIZED (SELECT mp.person_id, m.id, m.state, m.starts_on, m.ends_on, a.person_id AS payer FROM memberships.membership m
      JOIN memberships.membership_person mp ON mp.membership_id = m.id JOIN billing.account a ON a.id = m.account_id WHERE m.club_id = $1)
    SELECT p.id FROM people.person p JOIN platform.club_people($1) c ON c.person_id = p.id";

#[derive(Debug, Serialize, ToSchema)]
pub struct SampleMember {
    pub person_id: Uuid,
    pub name: String,
    /// Their number in the current system.
    pub old_id: Option<String>,
    /// Why this member was picked.
    pub why: Vec<String>,
    /// `waiting`, `right` or `wrong`.
    pub state: String,
    pub note: Option<String>,
    pub looked_by: Option<String>,
    /// Harbor's data on them changed after they were marked right.
    pub changed_since: bool,
    /// What to hold beside the current system, in the order a desk screen has it.
    pub facts: Vec<Fact>,
    pub version: i32,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

#[derive(FromRow)]
struct Picked {
    person_id: Uuid,
    why: Vec<String>,
    state: String,
    note: Option<String>,
    looked_by: Option<String>,
    seen: Option<String>,
    version: i32,
    name: String,
    old_id: Option<String>,
    facts: Value,
}

async fn sample(db: &mut PgConnection, move_id: Uuid, only: Option<Uuid>) -> Result<Vec<SampleMember>> {
    let rows: Vec<Picked> = sqlx::query_as(
        "SELECT l.person_id, l.why, l.state, l.note, l.actor ->> 'name' AS looked_by, l.seen, l.version, p.first_name || ' ' || p.last_name AS name,
           (SELECT source_key FROM platform.import_record r WHERE r.source = m.source AND r.file = 'people' AND r.target_id = p.id LIMIT 1) AS old_id,
           jsonb_build_array(
             jsonb_build_array('Birth date', p.birth_date),
             jsonb_build_array('Status', p.status),
             jsonb_build_array('Joined', p.joined_on),
             jsonb_build_array('Contact', (SELECT string_agg(coalesce(value, concat_ws(', ', line1, city)), '; ' ORDER BY kind, id) FROM people.person_contact WHERE person_id = p.id AND ended_at IS NULL)),
             jsonb_build_array('Family', (SELECT string_agg(o.first_name || ' ' || o.last_name, '; ' ORDER BY o.birth_date, o.id) FROM people.household_member h JOIN people.household_member x USING (household_id)
               JOIN people.person o ON o.id = x.person_id WHERE h.person_id = p.id AND x.person_id <> p.id AND h.left_on IS NULL AND x.left_on IS NULL)),
             jsonb_build_array('Memberships', (SELECT string_agg(c.name || ', ' || s.state || ', from ' || s.starts_on || coalesce(' to ' || s.ends_on, '') || ', ' || '[' || coalesce((SELECT sum(amount_minor) FROM memberships.membership_price_line WHERE membership_id = s.id AND ends_on IS NULL), 0) || ' ' || a.currency || '] ' || c.billing_cadence
                 || coalesce((SELECT ', paid by ' || string_agg(w.name, ' and ' ORDER BY w.own DESC, w.sorted_by) FROM platform.who_pays(m.club_id) w WHERE w.membership_id = s.id AND (w.ends_on IS NULL OR w.ends_on >= platform.today(m.club_id)) HAVING bool_or(w.person_id IS DISTINCT FROM p.id)), ''), '; ' ORDER BY s.starts_on, s.id)
               FROM memberships.membership s JOIN catalog.plan c ON c.id = s.plan_id JOIN billing.account a ON a.id = s.account_id
               WHERE s.club_id = m.club_id AND (a.person_id = p.id OR EXISTS (SELECT 1 FROM billing.split x JOIN billing.account xa ON xa.id = x.account_id WHERE x.membership_id = s.id AND xa.person_id = p.id)
                 OR EXISTS (SELECT 1 FROM memberships.membership_person mp WHERE mp.membership_id = s.id AND mp.person_id = p.id)))),
             jsonb_build_array('Frozen', (SELECT string_agg(f.starts_on || coalesce(' to ' || f.ends_on, ''), '; ' ORDER BY f.starts_on) FROM memberships.membership_freeze f
               JOIN memberships.membership_person mp ON mp.membership_id = f.membership_id WHERE mp.person_id = p.id AND (f.ends_on IS NULL OR f.ends_on >= platform.today(m.club_id)))),
             jsonb_build_array('Owes', (SELECT string_agg('[' || sum || ' ' || currency || ']', '; ') FROM (SELECT a.currency, sum(e.amount_minor) AS sum FROM billing.ledger_entry e
               JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = p.id AND a.club_id = m.club_id AND e.ledger_code = 'receivable' GROUP BY 1 HAVING sum(e.amount_minor) <> 0) o)),
             jsonb_build_array('Pays with', (SELECT string_agg(coalesce(t.label, t.kind), '; ' ORDER BY t.is_default DESC, t.id) FROM billing.payment_method t JOIN billing.account a ON a.id = t.account_id
               WHERE a.person_id = p.id AND a.club_id = m.club_id AND t.ended_at IS NULL))
           ) AS facts
         FROM platform.move_look l JOIN platform.move m ON m.id = l.move_id JOIN people.person p ON p.id = l.person_id
         WHERE l.move_id = $1 AND ($2::uuid IS NULL OR l.person_id = $2) ORDER BY l.position",
    )
    .bind(move_id)
    .bind(only)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let facts = facts(&r.facts);
            SampleMember {
                changed_since: r.state != "waiting" && r.seen.is_some_and(|s| s != seen(&facts)),
                facts,
                person_id: r.person_id,
                name: r.name,
                old_id: r.old_id,
                why: r.why,
                state: r.state,
                note: r.note,
                looked_by: r.looked_by,
                version: r.version,
            }
        })
        .collect())
}

/// Amounts come as `[12900 USD]`, because how many decimals a currency has is not the database's to know.
fn facts(rows: &Value) -> Vec<Fact> {
    let amounts = |text: &str| {
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('[') {
            out.push_str(before);
            let whole = after.split_once(']').and_then(|(inside, after)| {
                let (minor, currency) = inside.split_once(' ')?;
                Some((format!("{} {currency}", harbor_core::money::format(minor.parse().ok()?, currency)), after))
            });
            match whole {
                Some((amount, after)) => {
                    out.push_str(&amount);
                    rest = after;
                }
                None => {
                    out.push('[');
                    rest = after;
                }
            }
        }
        out + rest
    };
    let one = |f: &Value| Fact { label: f[0].as_str().unwrap_or_default().into(), value: f[1].as_str().map_or("Nothing".into(), amounts) };
    rows.as_array().into_iter().flatten().map(one).collect()
}

fn seen(facts: &[Fact]) -> String {
    let text: String = facts.iter().map(|f| format!("{}\t{}\n", f.label, f.value)).collect();
    hex::encode(&Sha256::digest(text)[..12])
}

/// What somebody owes and pays with is left out for whoever may not see it.
fn shown(caller: &Caller, mut member: SampleMember) -> SampleMember {
    if caller.need("accounts.read").is_err() {
        member.facts.retain(|f| !matches!(f.label.as_str(), "Owes" | "Pays with"));
        member.why.retain(|w| !matches!(w.as_str(), "Owes money" | "Has a credit"));
    }
    member
}

/// The members staff compare by eye, with what Harbor holds on each. What they owe and pay with takes `accounts.read`.
#[utoipa::path(get, path = "/v1/moves/{id}/sample", operation_id = "readSample", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [SampleMember])))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<SampleMember>>> {
    let mut db = app.pool.acquire().await?;
    one(&mut db, &caller, "people.read", id).await?;
    Ok(Json(sample(&mut db, id, None).await?.into_iter().map(|m| shown(&caller, m)).collect()))
}

/// Pick the members to compare: two of every awkward kind, then others up to the number chosen.
/// Asking again fills up the list and never drops anyone.
#[utoipa::path(post, path = "/v1/moves/{id}/sample", operation_id = "pickSample", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [SampleMember]), (status = 409, body = Problem)))]
pub async fn pick(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("imports.run")?;
    caller.need("people.read")?;
    let mut change = begin_change!(app, caller, headers, (), &format!("POST /v1/moves/{id}/sample"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, "imports.run", id).await?;
    let club = about.club()?;
    let mut picked: Vec<(Uuid, Vec<String>)> =
        sqlx::query_as("SELECT person_id, why FROM platform.move_look WHERE move_id = $1 ORDER BY position").bind(id).fetch_all(&mut **tx).await?;
    let before = picked.len();
    for (kind, test) in KINDS {
        let have = picked.iter().filter(|p| p.1.iter().any(|w| w == kind)).count() as i64;
        // The order looks random and stays the same, so picking again gives the same people.
        let sql = format!("{FROM} WHERE {test} AND p.id <> ALL($2) ORDER BY md5(p.id::text || $3), p.id LIMIT $4");
        let ids: Vec<Uuid> = picked.iter().map(|p| p.0).collect();
        let more: Vec<Uuid> =
            sqlx::query_scalar(crate::db::fixed(sql)).bind(club).bind(&ids).bind(id.to_string()).bind((EACH - have).max(0)).fetch_all(&mut **tx).await?;
        picked.extend(more.into_iter().map(|p| (p, vec![(*kind).to_string()])));
    }
    let ids: Vec<Uuid> = picked.iter().map(|p| p.0).collect();
    let sql = format!("{FROM} WHERE p.status = 'active' AND p.id <> ALL($2) ORDER BY md5(p.id::text || $3), p.id LIMIT $4");
    let rest: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(sql))
        .bind(club)
        .bind(&ids)
        .bind(id.to_string())
        .bind((i64::from(about.sample) - ids.len() as i64).max(0))
        .fetch_all(&mut **tx)
        .await?;
    picked.extend(rest.into_iter().map(|p| (p, vec!["An ordinary member".to_string()])));
    for (n, (person, why)) in picked.iter().enumerate().skip(before) {
        sqlx::query("INSERT INTO platform.move_look (id, move_id, person_id, position, why) VALUES ($1, $2, $3, $4, $5)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(person)
            .bind(n as i32)
            .bind(why)
            .execute(&mut **tx)
            .await?;
    }
    audit(tx, &caller.actor(), "move.sample_picked", ("move", id), None, None, Some(json!({ "people": picked.len() }))).await?;
    let all: Vec<_> = sample(tx, id, None).await?.into_iter().map(|m| shown(&caller, m)).collect();
    let answer = Answer::new(StatusCode::OK, 1, &all)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Verdict {
    /// `right` or `wrong`.
    pub state: String,
    /// What is wrong. Needed for `wrong`.
    pub note: Option<String>,
}

/// Say whether a member is the same here as in the current system.
#[utoipa::path(put, path = "/v1/moves/{id}/sample/{person}", operation_id = "markSample", tag = "Moving data", params(("id" = Uuid, Path), ("person" = Uuid, Path)), request_body = Verdict,
    responses((status = 200, body = SampleMember), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn mark(State(app): State<App>, caller: Caller, Path((id, person)): Path<(Uuid, Uuid)>, headers: HeaderMap, body: Sent<Verdict>) -> Result<Answer> {
    caller.need("people.write")?;
    let Json(body) = body?;
    if !matches!(body.state.as_str(), "right" | "wrong") {
        return Err(Error::invalid("state", "Say right or wrong."));
    }
    let note = body.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if body.state == "wrong" && note.is_none() {
        return Err(Error::invalid("note", "Say what is wrong, so that somebody can put it right."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/sample/{person}"));
    let tx = &mut change.tx;
    hold(tx, &caller, "people.write", id).await?;
    let missing = || Error::not_found("member in this list");
    let before = sample(tx, id, Some(person)).await?.pop().ok_or_else(missing)?;
    if expected_version(&headers)? != before.version {
        return Err(Error::stale());
    }
    sqlx::query("UPDATE platform.move_look SET state = $3, note = $4, actor = $5, looked_at = now(), seen = $6, version = version + 1 WHERE move_id = $1 AND person_id = $2")
        .bind(id)
        .bind(person)
        .bind(&body.state)
        .bind(note)
        .bind(caller.actor())
        .bind(seen(&before.facts))
        .execute(&mut **tx)
        .await?;
    audit(tx, &caller.actor(), "move.looked", ("move", id), Some(person), None, Some(json!({ "state": body.state }))).await?;
    let now = sample(tx, id, Some(person)).await?.pop().ok_or_else(missing)?;
    let answer = Answer::new(StatusCode::OK, now.version, &shown(&caller, now))?;
    change.finish(&app, answer).await
}
