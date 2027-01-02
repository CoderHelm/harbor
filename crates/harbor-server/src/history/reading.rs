//! Reading what was written down: all of it, or what is about one thing, for whoever may see it.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, FromRow, PgConnection, Postgres, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::words::{self, Chosen, Told};
use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::change::audit;
use crate::error::{Error, Problem, Result};
use crate::list_export::as_words;
use crate::people_find::looked_after_by;
use crate::schedule::time;

/// Something a line names, so that a page can link to it.
#[derive(Serialize, ToSchema)]
pub struct AuditLink {
    /// `person`, or a subject type such as `membership` or `staff_user`.
    pub kind: String,
    pub id: Uuid,
    /// Its name, as it stands in the title.
    pub text: String,
}

#[derive(Serialize, ToSchema)]
pub struct AuditEntry {
    pub id: Uuid,
    pub occurred_at: DateTime<Utc>,
    /// What was done, as a sentence. Days are written `2030-01-31` and amounts `135.45 USD`.
    pub title: String,
    pub details: Vec<String>,
    pub reason: Option<String>,
    /// Who did it, in words.
    pub by: String,
    pub club_id: Option<Uuid>,
    pub club: Option<String>,
    /// The time zone of the club, for showing the time.
    pub time_zone: Option<String>,
    /// How many lines this one stands for. Ask for them with `part_of`.
    pub count: Option<i32>,
    pub part_of: Option<Uuid>,
    /// How often it happened within the hour, for something that was refused.
    pub times: Option<i32>,
    pub links: Vec<AuditLink>,
    #[schema(value_type = Object)]
    pub actor: Value,
    pub action: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    /// The name of what it is about, when it has one.
    pub subject_name: Option<String>,
    pub person_id: Option<Uuid>,
    /// Empty once their record is gone.
    pub person_name: Option<String>,
    #[schema(value_type = Option<Object>)]
    pub before: Option<Value>,
    #[schema(value_type = Option<Object>)]
    pub after: Option<Value>,
}

#[derive(Serialize, ToSchema)]
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    pub next: Option<Uuid>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct AuditFind {
    /// Everything about this person.
    pub person_id: Option<Uuid>,
    /// Everything about one record: a membership, a class, a role, an API key and so on.
    pub subject_id: Option<Uuid>,
    /// Who did it: the id of someone on staff, a key or a member.
    pub by: Option<Uuid>,
    /// What was done, such as `membership cancel` or `access give`. All of the words have to fit.
    pub what: Option<String>,
    pub club_id: Option<Uuid>,
    /// The first day.
    pub from: Option<NaiveDate>,
    /// The last day.
    pub to: Option<NaiveDate>,
    /// Whose clock days and times go by, such as `America/New_York`. Without it, that of the club, or of most clubs.
    pub time_zone: Option<String>,
    pub at_least_minor: Option<i64>,
    pub at_most_minor: Option<i64>,
    /// The lines one line stands for.
    pub part_of: Option<Uuid>,
    /// The id of the last entry you have.
    pub after: Option<Uuid>,
    /// `false` leaves out who signed in and out.
    pub sign_ins: Option<bool>,
    pub limit: Option<i64>,
}

/// Which lines someone may see.
pub(super) struct Sight {
    /// None is every club.
    pub(super) clubs: Option<Vec<Uuid>>,
    /// Where they see the money of the club, which a cash drawer is a part of.
    bills: Option<Vec<Uuid>>,
    /// The emergency administrator sees no members and no money, so nothing that was done to them either.
    only: Option<&'static [&'static str]>,
}

impl Sight {
    pub(super) fn of(caller: &Caller) -> Result<Self> {
        let clubs = caller.clubs("audit.read")?;
        let bills = overlap(clubs.clone(), caller.clubs_or_none("billing.read"));
        Ok(Self { clubs, bills, only: caller.in_an_emergency().then_some(crate::sign_in_rule::EMERGENCY_SUBJECTS) })
    }

    /// Someone at some clubs sees what was done to people there, and the cash drawers there. The rest reaches every club.
    fn narrow(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(clubs) = &self.clubs {
            sql.push(" AND (EXISTS (SELECT 1 FROM people.listed r WHERE r.id = a.person_id AND ");
            for (n, part) in looked_after_by!("{}").split("{}").enumerate() {
                if n > 0 {
                    sql.push_bind(clubs.clone());
                }
                sql.push(part);
            }
            // A record that was merged into another is in no list.
            sql.push(") OR (a.person_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM people.listed r WHERE r.id = a.person_id) AND people.at_clubs(a.person_id, ");
            sql.push_bind(clubs.clone());
            sql.push(")) OR (a.subject_type = 'drawer' AND EXISTS (SELECT 1 FROM desk.drawer d WHERE d.id = a.subject_id AND (")
                .push_bind(self.bills.clone())
                .push("::uuid[] IS NULL OR d.club_id = ANY(")
                .push_bind(self.bills.clone())
                .push(")))))");
        }
        if let Some(only) = self.only {
            sql.push(" AND a.person_id IS NULL AND a.subject_type = ANY(").push_bind(only).push(")");
        }
    }
}

/// Up to this many actions are looked up one by one. More of them are found soon enough among the newest lines.
const FEW: usize = 40;

const SIGN_INS: &[&str] = &["session.started", "session.ended", "session.proved_again", "member.signed_in", "member.signed_out"];

/// What an amount is called in a line.
const AMOUNT: &str = "(SELECT (a.after->>k.name)::numeric FROM (VALUES (1, 'amount_minor'), (2, 'price_minor'), (3, 'total_minor')) k (n, name)
  WHERE jsonb_typeof(a.after->k.name) = 'number' ORDER BY k.n LIMIT 1)";

struct Search<'a> {
    sight: &'a Sight,
    q: &'a AuditFind,
    /// A person, and the records that were merged into theirs.
    people: Vec<Uuid>,
    actions: Option<Vec<Chosen>>,
    span: (Option<DateTime<Utc>>, Option<DateTime<Utc>>),
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
}

/// An action in the states that count.
fn one_of(sql: &mut QueryBuilder<Postgres>, chosen: &Chosen) {
    sql.push("(a.action = ").push_bind(chosen.action);
    if let Some((key, states, others)) = &chosen.only {
        sql.push(if *others { " AND coalesce(a.after->>" } else { " AND (a.after->>" }).push_bind(*key);
        sql.push(if *others { ", '') <> ALL(" } else { ") = ANY(" }).push_bind(states.clone()).push(")");
    }
    sql.push(")");
}

impl Search<'_> {
    /// Whoever asks about one record sees what happened to it, and not only the line that stands for many.
    fn is_about_one(&self) -> bool {
        self.q.person_id.is_some() || self.q.subject_id.is_some() || self.q.part_of.is_some()
    }

    fn branch(&self, sql: &mut QueryBuilder<Postgres>, actions: Option<&[Chosen]>) {
        sql.push("(SELECT a.id, a.occurred_at FROM platform.audit_log a WHERE true");
        if self.q.person_id.is_some() {
            sql.push(" AND a.person_id = ANY(").push_bind(self.people.clone()).push(")");
        }
        if let Some(id) = self.q.subject_id {
            sql.push(" AND a.subject_id = ").push_bind(id);
        }
        if let Some(part) = self.q.part_of {
            sql.push(" AND a.after->>'part_of' = ").push_bind(part.to_string()).push(" AND platform.in_another_line(a.action, a.after->>'part_of')");
        }
        // Someone at some clubs may not see the line that stands for many.
        if !self.is_about_one() && self.sight.clubs.is_none() {
            sql.push(" AND NOT platform.in_another_line(a.action, a.after->>'part_of')");
        }
        if let Some(by) = self.q.by {
            sql.push(" AND platform.as_id(a.actor->>'id') = ").push_bind(by);
        }
        if let Some(actions) = actions {
            sql.push(" AND (");
            for (n, chosen) in actions.iter().enumerate() {
                sql.push(if n == 0 { "" } else { " OR " });
                one_of(sql, chosen);
            }
            sql.push(")");
        }
        if self.q.sign_ins == Some(false) {
            sql.push(" AND a.action <> ALL(").push_bind(SIGN_INS).push(")");
        }
        if let Some(club) = self.q.club_id {
            sql.push(" AND a.club_id = ").push_bind(club);
        }
        if let Some(from) = self.span.0 {
            sql.push(" AND a.occurred_at >= ").push_bind(from);
        }
        if let Some(to) = self.span.1 {
            sql.push(" AND a.occurred_at < ").push_bind(to);
        }
        if let Some(least) = self.q.at_least_minor {
            sql.push(" AND ").push(AMOUNT).push(" >= ").push_bind(least);
        }
        if let Some(most) = self.q.at_most_minor {
            sql.push(" AND ").push(AMOUNT).push(" <= ").push_bind(most);
        }
        if let Some((at, id)) = self.after {
            sql.push(" AND (a.occurred_at, a.id) < (").push_bind(at).push(", ").push_bind(id).push(")");
        }
        self.sight.narrow(sql);
        sql.push(" ORDER BY a.occurred_at DESC, a.id DESC LIMIT ").push_bind(self.limit).push(")");
    }

    /// The newest lines. A few actions are each looked up along their own index, so that a rare one is found in a log of any length.
    async fn ids(&self, db: &mut PgConnection) -> Result<Vec<Uuid>> {
        let mut sql = QueryBuilder::new("SELECT id FROM (");
        match &self.actions {
            Some(actions) if !self.is_about_one() && actions.len() <= FEW => {
                for (n, chosen) in actions.iter().enumerate() {
                    sql.push(if n == 0 { "" } else { " UNION ALL " });
                    self.branch(&mut sql, Some(std::slice::from_ref(chosen)));
                }
            }
            actions => self.branch(&mut sql, actions.as_deref()),
        }
        sql.push(") l ORDER BY occurred_at DESC, id DESC LIMIT ").push_bind(self.limit);
        Ok(sql.build_query_scalar().fetch_all(db).await?)
    }
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    occurred_at: DateTime<Utc>,
    actor: Value,
    action: String,
    subject_type: String,
    subject_id: Uuid,
    person_id: Option<Uuid>,
    before: Option<Value>,
    after: Option<Value>,
    club_id: Option<Uuid>,
    club: Option<String>,
    time_zone: Option<String>,
    currency: Option<String>,
    person: Option<String>,
    with: Option<String>,
    subject: Option<String>,
    member: Option<String>,
    times: Option<i32>,
}

/// A name for each kind of thing that has one.
const SUBJECT: &str = "CASE a.subject_type
  WHEN 'move' THEN (SELECT name FROM platform.move WHERE id = a.subject_id)
  WHEN 'staff_user' THEN (SELECT name FROM platform.staff_user WHERE id = a.subject_id)
  WHEN 'role' THEN (SELECT name FROM platform.role WHERE id = a.subject_id)
  WHEN 'sign_in_provider' THEN (SELECT name FROM platform.sign_in_provider WHERE id = a.subject_id)
  WHEN 'api_key' THEN (SELECT name FROM platform.api_key WHERE id = a.subject_id)
  WHEN 'club' THEN (SELECT name FROM platform.club WHERE id = a.subject_id)
  WHEN 'members_look' THEN (SELECT name FROM platform.club WHERE id = a.subject_id)
  WHEN 'region' THEN (SELECT name FROM platform.region WHERE id = a.subject_id)
  WHEN 'club_set' THEN (SELECT name FROM platform.club_set WHERE id = a.subject_id)
  WHEN 'activity' THEN (SELECT name FROM bookings.activity WHERE id = a.subject_id)
  WHEN 'activity_group' THEN (SELECT name FROM bookings.activity_group WHERE id = a.subject_id)
  WHEN 'booking_rule' THEN (SELECT name FROM bookings.booking_rule WHERE id = a.subject_id)
  WHEN 'space' THEN (SELECT name FROM bookings.space WHERE id = a.subject_id)
  WHEN 'season' THEN (SELECT name FROM bookings.season WHERE id = a.subject_id)
  WHEN 'offering' THEN (SELECT name FROM bookings.offering WHERE id = a.subject_id)
  WHEN 'instructor' THEN (SELECT name FROM bookings.instructor WHERE id = a.subject_id)
  WHEN 'item' THEN (SELECT name FROM desk.item WHERE id = a.subject_id)
  WHEN 'pattern' THEN (SELECT coalesce(o.name, v.name) FROM bookings.pattern p JOIN bookings.activity v ON v.id = p.activity_id LEFT JOIN bookings.offering o ON o.id = p.offering_id WHERE p.id = a.subject_id)
  WHEN 'company' THEN (SELECT name FROM people.company WHERE id = a.subject_id)
  WHEN 'account' THEN (SELECT c.name FROM billing.account b JOIN people.company c ON c.id = b.company_id WHERE b.id = a.subject_id)
  WHEN 'invoice' THEN (SELECT c.name FROM billing.invoice i JOIN billing.account b ON b.id = i.account_id JOIN people.company c ON c.id = b.company_id WHERE i.id = a.subject_id)
  WHEN 'payment' THEN (SELECT c.name FROM billing.payment i JOIN billing.account b ON b.id = i.account_id JOIN people.company c ON c.id = b.company_id WHERE i.id = a.subject_id)
END";

async fn rows(db: &mut PgConnection, ids: &[Uuid], sight: &Sight) -> Result<Vec<Row>> {
    let person = |id: &str, more: &str| format!("(SELECT first_name || ' ' || last_name FROM people.person WHERE id = {id}{more})");
    let sql = format!(
        "SELECT a.id, a.occurred_at, a.actor, a.action, a.subject_type, a.subject_id, a.person_id, a.before, a.after, c.id AS club_id, c.name AS club, c.time_zone,
           c.currency::text AS currency, {} AS person, {} AS with, {SUBJECT} AS subject, CASE WHEN a.actor->>'kind' = 'member' THEN {} END AS member, r.times
         FROM unnest($1::uuid[]) WITH ORDINALITY AS u(id, n) JOIN platform.audit_log a ON a.id = u.id
         LEFT JOIN platform.club c ON c.id = coalesce(a.club_id, platform.as_id(a.after->>'club_id'), platform.club_of(a.subject_type, a.subject_id, a.person_id))
         LEFT JOIN platform.refusal r ON r.line_id = a.id ORDER BY u.n",
        person("a.person_id", ""),
        // The other person may be of a club this caller does not look after.
        person("platform.as_id(a.after->>'with_id')", " AND ($2::uuid[] IS NULL OR people.at_clubs(id, $2))"),
        person("platform.as_id(a.actor->>'id')", "")
    );
    Ok(sqlx::query_as(AssertSqlSafe(sql)).bind(ids).bind(&sight.clubs).fetch_all(db).await?)
}

/// Who did it, in words.
fn by(actor: &Value, member: Option<&str>) -> String {
    let name = |v: &Value| v["name"].as_str().filter(|n| !n.is_empty()).map(String::from);
    match actor["kind"].as_str().unwrap_or_default() {
        "key" => {
            let made = name(&actor["made_by"]).map_or(String::new(), |by| format!(", made by {by}"));
            format!("{} (API key{made})", name(actor).unwrap_or("A key".into()))
        }
        "member" => member.map(Into::into).or(name(actor)).unwrap_or("A member".into()),
        "clock" | "harbor" | "system" => match name(&actor["started_by"]) {
            Some(who) => format!("Harbor, after {who}"),
            None => name(actor).unwrap_or("Harbor".into()),
        },
        _ => name(actor).unwrap_or("Harbor".into()),
    }
}

/// What opens the lines this one stands for, and how many they are.
fn stands_for(action: &str, subject: Uuid, after: &Value) -> Option<(Uuid, i32)> {
    let part = match action {
        "release.published" => subject,
        "move.switched"
        | "move.returned"
        | "documents.recorded"
        | "method_links.made"
        | "switch_exceptions.accepted"
        | "cover.settled"
        | "prices.published_together" => after["part_of"].as_str()?.parse().ok()?,
        _ => return None,
    };
    let count = after["count"].as_i64().filter(|n| *n > 1)?;
    Some((part, count as i32))
}

fn entry(r: Row) -> AuditEntry {
    let none = Value::Null;
    let (was, now) = (r.before.as_ref().unwrap_or(&none), r.after.as_ref().unwrap_or(&none));
    let said = |k: &str| now[k].as_str().or(was[k].as_str()).map(String::from);
    // What a record of the content system was called then, as it stands in the sentence.
    let titled = ["content", "release", "image"].contains(&r.subject_type.as_str());
    let subject = r.subject.or_else(|| said("name")).or_else(|| said("title").filter(|_| titled));
    let told =
        Told { before: was, after: now, person: r.person.as_deref(), with: r.with.as_deref(), subject: subject.as_deref(), currency: r.currency.as_deref() };
    let words = words::say(&r.action, &told);
    let named = [("person", r.person_id, &r.person), (r.subject_type.as_str(), Some(r.subject_id), &subject)];
    let links = named.into_iter().filter_map(|(kind, id, text)| {
        let text = text.as_ref().filter(|t| words.title.contains(t.as_str()))?;
        Some(AuditLink { kind: kind.into(), id: id?, text: text.clone() })
    });
    let links = links.collect();
    let many = stands_for(&r.action, r.subject_id, now);
    let part_of = many.map(|m| m.0).or_else(|| now["part_of"].as_str()?.parse().ok());
    AuditEntry {
        id: r.id,
        occurred_at: r.occurred_at,
        title: words.title,
        details: words.details,
        reason: now["reason"].as_str().filter(|t| !t.is_empty()).map(Into::into),
        by: by(&r.actor, r.member.as_deref()),
        club_id: r.club_id,
        club: r.club,
        time_zone: r.time_zone,
        count: many.map(|m| m.1),
        part_of,
        times: r.times.filter(|n| *n > 1),
        links,
        actor: r.actor,
        action: r.action,
        subject_type: r.subject_type,
        subject_id: r.subject_id,
        subject_name: subject,
        person_id: r.person_id,
        person_name: r.person,
        before: r.before,
        after: r.after,
    }
}

/// The time zone that was asked for, or else the one most of the clubs are in.
pub(super) async fn zone(db: &mut PgConnection, asked: Option<&str>, club: Option<Uuid>, clubs: Option<&[Uuid]>) -> Result<Zone> {
    if let Some(name) = asked {
        return time::zone(name).map_err(|_| Error::invalid("time_zone", "Send a time zone such as America/New_York."));
    }
    let name: Option<String> = sqlx::query_scalar(
        "SELECT time_zone FROM platform.club WHERE ($1::uuid IS NULL OR id = $1) AND ($2::uuid[] IS NULL OR id = ANY($2)) GROUP BY time_zone ORDER BY count(*) DESC, time_zone LIMIT 1",
    )
    .bind(club)
    .bind(clubs)
    .fetch_optional(db)
    .await?;
    time::zone(name.as_deref().unwrap_or("UTC"))
}

/// A line is told by the clock of its own club, unless one clock was asked for.
pub(super) fn clock(asked: Option<&str>, line: &AuditEntry, home: Zone) -> Result<Zone> {
    line.time_zone.as_deref().filter(|_| asked.is_none()).map_or(Ok(home), time::zone)
}

fn split(what: &str) -> Vec<&str> {
    what.split([' ', ',']).filter(|w| !w.is_empty()).collect()
}

pub(super) async fn page(db: &mut PgConnection, sight: &Sight, q: AuditFind, most: i64) -> Result<AuditPage> {
    let after = match q.after {
        None => None,
        Some(id) => {
            let row: Option<(DateTime<Utc>, Uuid)> =
                sqlx::query_as("SELECT occurred_at, id FROM platform.audit_log WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
            Some(row.ok_or_else(|| Error::invalid("after", "Start from the first page again."))?)
        }
    };
    let actions = match q.what.as_deref().map(split).filter(|w| !w.is_empty()) {
        None => None,
        Some(tags) => {
            let found = words::tagged(&tags);
            if found.is_empty() {
                return Err(Error::invalid("what", "Nothing Harbor writes down is called that. Ask for the choices at /v1/audit-log/filters."));
            }
            Some(found)
        }
    };
    let mut span = (None, None);
    if q.from.is_some() || q.to.is_some() {
        let zone = zone(db, q.time_zone.as_deref(), q.club_id, sight.clubs.as_deref()).await?;
        span = (q.from.map(|d| time::span(zone, d, d).0), q.to.map(|d| time::span(zone, d, d).1));
    }
    let people = match q.person_id {
        Some(person) => sqlx::query_scalar("SELECT $1 UNION SELECT id FROM people.person WHERE merged_into = $1").bind(person).fetch_all(&mut *db).await?,
        None => vec![],
    };
    let limit = q.limit.unwrap_or(50).clamp(1, most);
    let mut ids = Search { sight, q: &q, people, actions, span, after, limit: limit + 1 }.ids(db).await?;
    let more = ids.len() as i64 > limit;
    ids.truncate(limit as usize);
    let entries: Vec<AuditEntry> = rows(db, &ids, sight).await?.into_iter().map(entry).collect();
    let next = entries.last().filter(|_| more).map(|e| e.id);
    Ok(AuditPage { entries, next })
}

/// Who did what, newest first.
#[utoipa::path(get, path = "/v1/audit-log", operation_id = "readAuditLog", tag = "Audit", params(AuditFind),
    responses((status = 200, body = AuditPage), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<AuditFind>) -> Result<Json<AuditPage>> {
    let sight = Sight::of(&caller)?;
    Ok(Json(page(&mut *app.pool.acquire().await?, &sight, q, 200).await?))
}

/// The most lines one file holds.
const FILE_LINES: usize = 100_000;

/// The same lines as a file for a spreadsheet, up to 100,000 of them, from the clubs whose lists the caller may export.
/// Only for a person who signed in within the last ten minutes.
#[utoipa::path(get, path = "/v1/audit-log.csv", operation_id = "downloadAuditLog", tag = "Audit", params(AuditFind),
    responses((status = 200, body = String, content_type = "text/csv"), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn download(State(app): State<App>, caller: Caller, Query(mut q): Query<AuditFind>) -> Result<Response> {
    let mut sight = Sight::of(&caller)?;
    sight.clubs = overlap(sight.clubs, caller.clubs("export.read")?);
    sight.bills = overlap(sight.bills, sight.clubs.clone());
    caller.proved_person()?;
    let mut db = app.pool.acquire().await?;
    let mut out = csv::Writer::from_writer(Vec::new());
    let broken = |e: csv::Error| Error::Broken(e.into());
    out.write_record(["time", "time_zone", "by", "what", "details", "reason", "club", "times", "stands_for", "action", "id"]).map_err(broken)?;
    let home = zone(&mut db, q.time_zone.as_deref(), q.club_id, sight.clubs.as_deref()).await?;
    (q.limit, q.after) = (Some(1000), None);
    let mut lines = 0;
    loop {
        let page = page(&mut db, &sight, q.clone(), 1000).await?;
        for e in page.entries {
            lines += 1;
            let zone = clock(q.time_zone.as_deref(), &e, home)?;
            let count = |n: Option<i32>| n.map(|n| n.to_string()).unwrap_or_default();
            out.write_record([
                time::local(zone, e.occurred_at).format("%Y-%m-%d %H:%M:%S").to_string(),
                zone.name().into(),
                as_words(&e.by),
                as_words(&e.title),
                as_words(&e.details.join(". ")),
                as_words(&e.reason.unwrap_or_default()),
                as_words(&e.club.unwrap_or_default()),
                count(e.times),
                count(e.count),
                e.action,
                e.id.to_string(),
            ])
            .map_err(broken)?;
        }
        q.after = page.next;
        if q.after.is_none() || lines >= FILE_LINES {
            break;
        }
    }
    let bytes = out.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?;
    audit(&mut db, &caller.actor(), "history.downloaded", ("staff_user", caller.id()), q.person_id, None, Some(json!({ "lines": lines, "find": q }))).await?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"activity.csv\"")], bytes).into_response())
}

#[derive(FromRow)]
pub(super) struct Doer {
    pub id: Uuid,
    pub name: String,
    pub key: bool,
}

/// Staff and API keys by name. Someone at some clubs gets those named on the newest lines they may see.
pub(super) async fn doers(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Vec<Doer>> {
    let Some(clubs) = clubs else {
        let all = "SELECT id, name, false AS key FROM platform.staff_user UNION ALL SELECT id, name, true FROM platform.api_key ORDER BY name, id";
        return Ok(sqlx::query_as(all).fetch_all(db).await?);
    };
    let sql = "SELECT DISTINCT ON (name, id) id, name, key FROM (
                 SELECT platform.as_id(actor->>'id') AS id, actor->>'name' AS name, actor->>'kind' = 'key' AS key FROM platform.audit_log
                 WHERE club_id = ANY($1) AND people.at_clubs(person_id, $1) AND actor->>'kind' IN ('staff', 'key') ORDER BY occurred_at DESC, id DESC LIMIT 2000) l
               WHERE id IS NOT NULL AND name IS NOT NULL ORDER BY name, id";
    Ok(sqlx::query_as(sql).bind(clubs).fetch_all(db).await?)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct AuditChoice {
    /// What to send: words for `what`, an id for `by` and `club_id`.
    pub value: String,
    pub label: String,
}

#[derive(Serialize, ToSchema)]
pub struct AuditChoices {
    pub what: Vec<AuditChoice>,
    /// Staff and API keys.
    pub by: Vec<AuditChoice>,
    pub clubs: Vec<AuditChoice>,
}

/// What the activity list can be filtered by.
#[utoipa::path(get, path = "/v1/audit-log/filters", operation_id = "listAuditFilters", tag = "Audit", responses((status = 200, body = AuditChoices)))]
pub async fn filters(State(app): State<App>, caller: Caller) -> Result<Json<AuditChoices>> {
    let mine = caller.clubs("audit.read")?;
    let what = words::TOPICS.iter().map(|(value, label)| AuditChoice { value: value.to_string(), label: label.to_string() }).collect();
    let by = doers(&mut *app.pool.acquire().await?, mine.as_deref()).await?;
    let by = by.into_iter().map(|d| AuditChoice { value: d.id.to_string(), label: if d.key { format!("{} (API key)", d.name) } else { d.name } }).collect();
    let clubs = sqlx::query_as("SELECT id::text AS value, name AS label FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1) ORDER BY name")
        .bind(mine)
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(AuditChoices { what, by, clubs }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct AuditGap {
    /// The route that changed something and wrote nothing down.
    pub route: String,
    pub times: i64,
    pub last_at: DateTime<Utc>,
}

/// Changes of the last 30 days that Harbor did not write down. The list is empty when all is well.
#[utoipa::path(get, path = "/v1/audit-log/gaps", operation_id = "listAuditGaps", tag = "Audit", responses((status = 200, body = [AuditGap])))]
pub async fn gaps(State(app): State<App>, caller: Caller) -> Result<Json<Vec<AuditGap>>> {
    caller.need("settings.manage")?;
    let sql = "SELECT after->>'route' AS route, count(*) AS times, max(occurred_at) AS last_at FROM platform.audit_log
               WHERE action = 'change.unrecorded' AND occurred_at > now() - interval '30 days' GROUP BY 1 ORDER BY 3 DESC";
    Ok(Json(sqlx::query_as(sql).fetch_all(&app.pool).await?))
}
