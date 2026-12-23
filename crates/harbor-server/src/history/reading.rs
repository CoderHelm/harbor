//! Reading what was written down: all of it, or what is about one thing, for whoever may see it.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, FromRow, PgConnection, Postgres, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::looked;
use super::words::{self, Told};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};
use crate::people;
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
    /// The device it was done on.
    pub from: Option<String>,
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
    /// Empty once their record was erased.
    pub person_name: Option<String>,
    /// A second thing it is about, such as the class of a booking.
    pub with_id: Option<Uuid>,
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

#[derive(Clone, Default, Deserialize, Serialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct AuditFind {
    /// Everything about this person.
    pub person_id: Option<Uuid>,
    /// With `subject_id`: `membership`, `session`, `booking`, `staff_user`, `role`, `api_key` and so on.
    pub subject_type: Option<String>,
    pub subject_id: Option<Uuid>,
    /// Who did it: the id of a member of staff, a key or a member.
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
    pub limit: Option<i64>,
}

/// Which lines someone may see: any of these is enough.
struct Sight(Vec<Part>);

struct Part {
    /// None is every action.
    actions: Option<Vec<&'static str>>,
    /// None is every club.
    clubs: Option<Vec<Uuid>>,
}

/// Lines about a person themselves, which belong to every club that knows the person.
const PERSONAL: &str = "people.read";

fn opens(kind: &str) -> &'static str {
    match kind {
        "membership" | "price_increase" => "memberships.read",
        "session" | "booking" | "pattern" | "offering" | "season" | "enrolment" | "team" | "instructor" | "space" | "activity" => "schedule.read",
        "content" | "release" | "image" => "content.read",
        "account" | "invoice" | "payment" | "gift_card" | "billing_run" | "deposit" => "billing.read",
        _ => "audit.read",
    }
}

/// The clubs where the caller has this right. A key that only reads content is for a website, which sees no drafts and none of their history.
fn clubs_of(caller: &Caller, permission: &str) -> Result<Option<Vec<Uuid>>> {
    match caller {
        Caller::Key { .. } if permission == "content.read" => caller.clubs("content.write"),
        _ => caller.clubs(permission),
    }
}

async fn sight(db: &mut PgConnection, caller: &Caller, q: &mut AuditFind) -> Result<Sight> {
    let mut parts = Vec::new();
    match caller.clubs("audit.read") {
        Ok(clubs) => parts.push(Part { actions: None, clubs }),
        // Without that right someone sees the history of what they may see, and nothing else.
        Err(no) if q.person_id.is_none() && q.subject_id.is_none() => return Err(no),
        Err(no) => match &q.subject_type {
            Some(kind) if q.person_id.is_none() => {
                if opens(kind) == "audit.read" {
                    return Err(no);
                }
                clubs_of(caller, opens(kind))?;
            }
            _ => {}
        },
    }
    if let Some(person) = q.person_id {
        q.person_id = Some(people::known_at(db, person, &caller.clubs(PERSONAL)?).await?);
    }
    if parts.iter().any(|p| p.clubs.is_none()) {
        return Ok(Sight(parts));
    }
    if q.person_id.is_some() || q.subject_id.is_some() {
        for (permission, actions) in words::areas() {
            if let Ok(clubs) = clubs_of(caller, permission) {
                let clubs = if permission == PERSONAL && q.person_id.is_some() { None } else { clubs };
                parts.push(Part { actions: Some(actions), clubs });
            }
        }
    }
    Ok(Sight(parts))
}

/// Up to this many actions are looked up one by one. More of them are found soon enough among the newest lines.
const FEW: usize = 40;

/// One way into the log, along an index.
enum Way {
    All,
    Person(Vec<Uuid>),
    Subject(Uuid),
    With(Uuid),
    PartOf(Uuid),
    Club(Uuid),
}

struct Search<'a> {
    sight: &'a Sight,
    q: &'a AuditFind,
    actions: Option<Vec<&'static str>>,
    span: (Option<DateTime<Utc>>, Option<DateTime<Utc>>),
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
}

impl Search<'_> {
    /// The newest lines along one way. Each branch of the query is short, whatever the size of the log.
    fn branch(&self, sql: &mut QueryBuilder<Postgres>, way: &Way, action: Option<&'static str>) {
        sql.push("(SELECT id, occurred_at FROM platform.audit_log WHERE ");
        match way {
            Way::All => sql.push("true"),
            Way::Person(ids) => sql.push("person_id = ANY(").push_bind(ids.clone()).push(")"),
            Way::Subject(id) => sql.push("subject_id = ").push_bind(*id),
            Way::With(id) => sql.push("with_id = ").push_bind(*id),
            Way::PartOf(id) => sql.push("part_of = ").push_bind(*id).push(" AND stands_for IS NULL"),
            Way::Club(id) => sql.push("club_id = ").push_bind(*id),
        };
        // One line for an action on many. Whoever asks about one of them sees its own.
        if !matches!(way, Way::Person(_) | Way::Subject(_) | Way::PartOf(_)) {
            sql.push(" AND (part_of IS NULL OR stands_for IS NOT NULL)");
        }
        if let Some(by) = self.q.by {
            sql.push(" AND actor_id = ").push_bind(by);
        }
        match (action, &self.actions) {
            (Some(one), _) => {
                sql.push(" AND action = ").push_bind(one);
            }
            (None, Some(all)) => {
                sql.push(" AND action = ANY(").push_bind(all.clone()).push(")");
            }
            _ => {}
        }
        if let Some(club) = self.q.club_id {
            sql.push(" AND club_id = ").push_bind(club);
        }
        if let Some(from) = self.span.0 {
            sql.push(" AND occurred_at >= ").push_bind(from);
        }
        if let Some(to) = self.span.1 {
            sql.push(" AND occurred_at < ").push_bind(to);
        }
        if let Some(least) = self.q.at_least_minor {
            sql.push(" AND amount_minor >= ").push_bind(least);
        }
        if let Some(most) = self.q.at_most_minor {
            sql.push(" AND amount_minor <= ").push_bind(most);
        }
        if let Some((at, id)) = self.after {
            sql.push(" AND (occurred_at, id) < (").push_bind(at).push(", ").push_bind(id).push(")");
        }
        if !self.sight.0.iter().any(|p| p.actions.is_none() && p.clubs.is_none()) {
            sql.push(" AND (false");
            for part in &self.sight.0 {
                sql.push(" OR (true");
                if let Some(actions) = &part.actions {
                    sql.push(" AND action = ANY(").push_bind(actions.clone()).push(")");
                }
                if let Some(clubs) = &part.clubs {
                    sql.push(" AND club_id = ANY(").push_bind(clubs.clone()).push(")");
                }
                sql.push(")");
            }
            sql.push(")");
        }
        sql.push(" ORDER BY occurred_at DESC, id DESC LIMIT ").push_bind(self.limit).push(")");
    }

    async fn ids(&self, db: &mut PgConnection) -> Result<Vec<Uuid>> {
        let q = self.q;
        let ways = match (q.part_of, q.person_id, q.subject_id) {
            (Some(part), ..) => vec![Way::PartOf(part)],
            (_, Some(person), _) => {
                // What was written about a record that was made one with theirs is theirs too.
                let all: Vec<Uuid> =
                    sqlx::query_scalar("SELECT id FROM people.person WHERE id = $1 OR merged_into = $1").bind(person).fetch_all(&mut *db).await?;
                vec![Way::Person(all)]
            }
            (_, _, Some(id)) => vec![Way::Subject(id), Way::With(id)],
            _ => match (&self.sight.0[..], q.club_id) {
                ([Part { actions: None, clubs: Some(clubs) }], None) if self.actions.is_none() => clubs.iter().map(|c| Way::Club(*c)).collect(),
                _ => vec![Way::All],
            },
        };
        let each: Vec<Option<&'static str>> = match &self.actions {
            Some(actions) if matches!(ways[..], [Way::All]) && actions.len() <= FEW => actions.iter().map(|a| Some(*a)).collect(),
            _ => vec![None],
        };
        if ways.is_empty() || each.is_empty() {
            return Ok(vec![]);
        }
        let mut sql = QueryBuilder::new("SELECT id FROM (");
        let mut first = true;
        for way in &ways {
            for action in &each {
                if !std::mem::take(&mut first) {
                    sql.push(" UNION ");
                }
                self.branch(&mut sql, way, *action);
            }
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
    with_id: Option<Uuid>,
    part_of: Option<Uuid>,
    stands_for: Option<i32>,
    was: Option<Value>,
    now: Option<Value>,
    club: Option<String>,
    time_zone: Option<String>,
    person: Option<String>,
    with: Option<String>,
    subject: Option<String>,
    holder: Option<String>,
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
  WHEN 'activity' THEN (SELECT name FROM bookings.activity WHERE id = a.subject_id)
  WHEN 'activity_group' THEN (SELECT name FROM bookings.activity_group WHERE id = a.subject_id)
  WHEN 'booking_rule' THEN (SELECT name FROM bookings.booking_rule WHERE id = a.subject_id)
  WHEN 'space' THEN (SELECT name FROM bookings.space WHERE id = a.subject_id)
  WHEN 'season' THEN (SELECT name FROM bookings.season WHERE id = a.subject_id)
  WHEN 'offering' THEN (SELECT name FROM bookings.offering WHERE id = a.subject_id)
  WHEN 'instructor' THEN (SELECT name FROM bookings.instructor WHERE id = a.subject_id)
  WHEN 'pattern' THEN (SELECT coalesce(o.name, v.name) FROM bookings.pattern p JOIN bookings.activity v ON v.id = p.activity_id LEFT JOIN bookings.offering o ON o.id = p.offering_id WHERE p.id = a.subject_id)
  WHEN 'account' THEN (SELECT c.name FROM billing.account b JOIN people.company c ON c.id = b.company_id WHERE b.id = a.subject_id)
  WHEN 'invoice' THEN (SELECT c.name FROM billing.invoice i JOIN billing.account b ON b.id = i.account_id JOIN people.company c ON c.id = b.company_id WHERE i.id = a.subject_id)
  WHEN 'payment' THEN (SELECT c.name FROM billing.payment i JOIN billing.account b ON b.id = i.account_id JOIN people.company c ON c.id = b.company_id WHERE i.id = a.subject_id)
END";

/// Who held the membership on the day of the line. The line itself belongs to its payer, who may be somebody else.
const HOLDER: &str = "CASE WHEN a.subject_type = 'membership' THEN (SELECT h.first_name || ' ' || h.last_name FROM memberships.membership_person m JOIN people.person h ON h.id = m.person_id
  WHERE m.membership_id = a.subject_id ORDER BY m.role = 'holder' DESC, m.starts_on <= (a.occurred_at AT TIME ZONE coalesce(c.time_zone, 'UTC'))::date DESC, m.starts_on DESC, m.id LIMIT 1) END";

async fn rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Row>> {
    let person = |id: &str| format!("(SELECT first_name || ' ' || last_name FROM people.person WHERE id = {id})");
    let sql = format!(
        "SELECT a.id, a.occurred_at, a.actor, a.action, a.subject_type, a.subject_id, a.person_id, a.before, a.after, a.club_id, a.with_id, a.part_of, a.stands_for,
           p.before AS was, p.after AS now, c.name AS club, c.time_zone, {} AS person, {} AS with, {SUBJECT} AS subject, {HOLDER} AS holder,
           CASE WHEN a.actor_kind IN ('member', 'person') THEN {} END AS member, r.times
         FROM unnest($1::uuid[]) WITH ORDINALITY AS u(id, n) JOIN platform.audit_log a ON a.id = u.id LEFT JOIN platform.audit_private p ON p.line_id = a.id
         LEFT JOIN platform.club c ON c.id = a.club_id LEFT JOIN platform.refusal r ON r.line_id = a.id ORDER BY u.n",
        person("a.person_id"),
        person("a.with_id"),
        person("a.actor_id")
    );
    Ok(sqlx::query_as(AssertSqlSafe(sql)).bind(ids).fetch_all(db).await?)
}

/// Puts what is kept beside a line back into it.
fn whole(line: Option<Value>, private: Option<Value>) -> Option<Value> {
    match (line, private) {
        (Some(Value::Object(mut a)), Some(Value::Object(b))) => {
            a.extend(b);
            Some(a.into())
        }
        (line, private) => line.or(private),
    }
}

/// Who did it, in words.
fn by(actor: &Value, member: Option<&str>) -> String {
    let name = |v: &Value| v["name"].as_str().filter(|n| !n.is_empty()).map(String::from);
    match actor["kind"].as_str().unwrap_or_default() {
        "key" => {
            let made = name(&actor["made_by"]).map_or(String::new(), |by| format!(", made by {by}"));
            format!("{} (API key{made})", name(actor).unwrap_or("A key".into()))
        }
        "member" | "person" => {
            let who = member.unwrap_or("Someone whose record was erased");
            match actor["app"]["name"].as_str().or(actor["app"].as_str()) {
                Some(app) => format!("{who}, through {app}"),
                None => who.into(),
            }
        }
        "former" => "From your former system".into(),
        "clock" | "harbor" | "system" => match name(&actor["started_by"]) {
            Some(who) => format!("Harbor, after {who}"),
            None => name(actor).unwrap_or("Harbor".into()),
        },
        _ => name(actor).unwrap_or("Harbor".into()),
    }
}

fn entry(r: Row) -> AuditEntry {
    let (before, mut after) = (whole(r.before, r.was), whole(r.after, r.now));
    if let Some(all) = after.as_mut().and_then(Value::as_object_mut) {
        all.remove("print");
    }
    let (was, now) = (before.clone().unwrap_or_default(), after.clone().unwrap_or_default());
    // What a record of the content system was called then, as it stands in the sentence.
    let title = now["title"].as_str().or(was["title"].as_str()).filter(|_| words::has_title(&r.action));
    let subject = r.subject.or_else(|| title.or(now["name"].as_str().or(was["name"].as_str())).map(Into::into));
    let said = match (now["title"].as_str(), r.with_id) {
        // An older line that brought its own words.
        (Some(title), None) if !words::has_title(&r.action) => {
            words::Said { title: title.into(), details: now["says"].as_str().map(Into::into).into_iter().collect() }
        }
        _ => words::say(
            &r.action,
            &Told { before: &was, after: &now, person: r.person.as_deref(), with: r.with.as_deref(), subject: subject.as_deref(), holder: r.holder.as_deref() },
        ),
    };
    let mut links = Vec::new();
    let named = [("person", r.person_id, &r.person), ("person", r.with_id, &r.with), (r.subject_type.as_str(), Some(r.subject_id), &subject)];
    for (kind, id, text) in named {
        if let (Some(id), Some(text)) = (id, text)
            && said.title.contains(text.as_str())
        {
            links.push(AuditLink { kind: kind.into(), id, text: text.clone() });
        }
    }
    AuditEntry {
        id: r.id,
        occurred_at: r.occurred_at,
        title: said.title,
        details: said.details,
        reason: now["reason"].as_str().filter(|t| !t.is_empty()).map(Into::into),
        by: by(&r.actor, r.member.as_deref()),
        from: r.actor["from"].as_str().filter(|t| !t.is_empty()).map(Into::into),
        club_id: r.club_id,
        club: r.club,
        time_zone: r.time_zone,
        count: r.stands_for.filter(|n| *n > 1),
        part_of: r.part_of,
        times: r.times.filter(|n| *n > 1),
        links,
        actor: r.actor,
        action: r.action,
        subject_type: r.subject_type,
        subject_id: r.subject_id,
        subject_name: subject,
        person_id: r.person_id,
        person_name: r.person,
        with_id: r.with_id,
        before,
        after,
    }
}

/// The newest lines about one person, of these kinds, for a page that has looked at who may see them.
pub(crate) async fn newest(db: &mut PgConnection, person: Uuid, actions: &[&str], most: i64) -> Result<Vec<AuditEntry>> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM platform.audit_log WHERE person_id IN (SELECT id FROM people.person WHERE id = $1 OR merged_into = $1) AND action = ANY($2)
         ORDER BY occurred_at DESC, id DESC LIMIT $3",
    )
    .bind(person)
    .bind(actions)
    .bind(most)
    .fetch_all(&mut *db)
    .await?;
    Ok(rows(db, &ids).await?.into_iter().map(entry).collect())
}

/// The time zone that was asked for, or else the one most of the clubs are in.
pub(super) async fn zone(db: &mut PgConnection, asked: Option<&str>, club: Option<Uuid>, clubs: Option<&[Uuid]>) -> Result<Tz> {
    if let Some(name) = asked {
        return name.parse().map_err(|_| Error::invalid("time_zone", "Send a time zone such as America/New_York."));
    }
    let name: Option<String> = sqlx::query_scalar(
        "SELECT time_zone FROM platform.club WHERE ($1::uuid IS NULL OR id = $1) AND ($2::uuid[] IS NULL OR id = ANY($2)) GROUP BY time_zone ORDER BY count(*) DESC, time_zone LIMIT 1",
    )
    .bind(club)
    .bind(clubs)
    .fetch_optional(db)
    .await?;
    name.as_deref().map_or(Ok(chrono_tz::UTC), time::zone)
}

/// A line is told by the clock of its own club, unless one clock was asked for.
pub(super) fn clock(asked: Option<&str>, line: &AuditEntry, home: Tz) -> Result<Tz> {
    line.time_zone.as_deref().filter(|_| asked.is_none()).map_or(Ok(home), time::zone)
}

fn split(what: &str) -> Vec<&str> {
    what.split([' ', ',']).filter(|w| !w.is_empty()).collect()
}

pub(super) async fn page(db: &mut PgConnection, caller: &Caller, mut q: AuditFind, most: i64) -> Result<AuditPage> {
    let sight = sight(db, caller, &mut q).await?;
    if q.subject_id.is_some() != q.subject_type.is_some() {
        return Err(Error::invalid("subject_type", "Send subject_type and subject_id together."));
    }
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
        let zone = zone(db, q.time_zone.as_deref(), q.club_id, caller.any_clubs().as_deref()).await?;
        span = (q.from.map(|d| time::span(zone, d, d).0), q.to.map(|d| time::span(zone, d, d).1));
    }
    let limit = q.limit.unwrap_or(50).clamp(1, most);
    let mut ids = Search { sight: &sight, q: &q, actions, span, after, limit: limit + 1 }.ids(db).await?;
    let more = ids.len() as i64 > limit;
    ids.truncate(limit as usize);
    let entries: Vec<AuditEntry> = rows(db, &ids).await?.into_iter().map(entry).collect();
    let next = entries.last().filter(|_| more).map(|e| e.id);
    Ok(AuditPage { entries, next })
}

/// Who did what, newest first. Without `audit.read` it answers only about one person or one thing you may see,
/// and leaves out health, documents and access.
#[utoipa::path(get, path = "/v1/audit-log", operation_id = "readAuditLog", tag = "Audit", params(AuditFind),
    responses((status = 200, body = AuditPage), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<AuditFind>) -> Result<Json<AuditPage>> {
    Ok(Json(page(&mut *app.pool.acquire().await?, &caller, q, 200).await?))
}

/// The most lines one file holds.
const FILE_LINES: usize = 100_000;

/// The same lines as a file for a spreadsheet, up to 100,000 of them.
#[utoipa::path(get, path = "/v1/audit-log.csv", operation_id = "downloadAuditLog", tag = "Audit", params(AuditFind), responses((status = 200, body = String, content_type = "text/csv")))]
pub async fn download(State(app): State<App>, caller: Caller, Query(mut q): Query<AuditFind>) -> Result<Response> {
    let mut db = app.pool.acquire().await?;
    let mut out = csv::Writer::from_writer(Vec::new());
    let broken = |e: csv::Error| Error::Broken(e.into());
    out.write_record(["time", "time_zone", "by", "from", "what", "details", "reason", "club", "times", "stands_for", "action", "id"]).map_err(broken)?;
    // A value starting like a formula would run when the file is opened in a spreadsheet.
    let plain = |v: String| if v.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{v}") } else { v };
    let home = zone(&mut db, q.time_zone.as_deref(), q.club_id, caller.any_clubs().as_deref()).await?;
    (q.limit, q.after) = (Some(1000), None);
    let mut lines = 0;
    loop {
        let page = page(&mut db, &caller, q.clone(), 1000).await?;
        for e in page.entries {
            lines += 1;
            let zone = clock(q.time_zone.as_deref(), &e, home)?;
            let count = |n: Option<i32>| n.map(|n| n.to_string()).unwrap_or_default();
            out.write_record([
                time::local(zone, e.occurred_at).format("%Y-%m-%d %H:%M:%S").to_string(),
                zone.name().into(),
                plain(e.by),
                plain(e.from.unwrap_or_default()),
                plain(e.title),
                plain(e.details.join(" ")),
                plain(e.reason.unwrap_or_default()),
                plain(e.club.unwrap_or_default()),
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
    looked(&app, &caller.actor(), "history.downloaded", ("audit_log", caller.id()), q.person_id, Some(json!({ "lines": lines }))).await?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"activity.csv\"")], bytes).into_response())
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
    let by = sqlx::query_as(
        "SELECT id::text AS value, name AS label FROM platform.staff_user UNION ALL SELECT id::text, name || ' (API key)' FROM platform.api_key ORDER BY 2, 1",
    )
    .fetch_all(&app.pool)
    .await?;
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
