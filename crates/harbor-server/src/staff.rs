//! The people who work in Harbor, and the roles they hold.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller, PERMISSIONS};
use crate::change::{self, Answer, Begin, audit, event};
use crate::directory::{self, Act, PASSWORD, Question};
use crate::error::{Error, Problem, Result, Sent};
use crate::{regions, signin};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Grant {
    pub role_id: Uuid,
    /// The clubs that were named. Null for every club, and empty for a role over regions only.
    pub clubs: Option<Vec<Uuid>>,
    /// The regions it is over. It counts at the clubs that are in them at that moment.
    #[serde(default)]
    pub regions: Option<Vec<Uuid>>,
}

impl Grant {
    fn over(&self) -> &[Uuid] {
        self.regions.as_deref().unwrap_or_default()
    }

    /// Whether both say the same, in whatever order.
    fn same(&self, other: &Grant) -> bool {
        let sorted = |ids: &[Uuid]| ids.iter().copied().collect::<BTreeSet<_>>();
        self.role_id == other.role_id && self.clubs.as_deref().map(sorted) == other.clubs.as_deref().map(sorted) && sorted(self.over()) == sorted(other.over())
    }
}

/// A role as it counts now: a region is worked out to its clubs.
#[derive(Clone, Debug, FromRow)]
pub struct Counts {
    role_id: Uuid,
    /// None is every club.
    clubs: Option<Vec<Uuid>>,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct StaffWay {
    /// Null for a password account.
    pub provider_id: Option<Uuid>,
    pub name: String,
    pub email: String,
}

#[derive(Serialize, ToSchema)]
pub struct StaffMember {
    pub id: Uuid,
    pub name: String,
    pub email: String,
    /// The number the club gives them, where it gives one.
    pub number: Option<String>,
    /// `active`, `invited` until the first sign in, `waiting` for a role, or `off`.
    pub state: String,
    /// Roles given by name.
    pub roles: Vec<Grant>,
    /// Roles that come from directory groups.
    pub group_roles: Vec<Grant>,
    /// All of them as they count now.
    #[serde(skip)]
    #[schema(ignore)]
    pub counts: Vec<Counts>,
    pub ways: Vec<StaffWay>,
    /// Whether one of these is a company directory that is on. A role that needs one waits without it.
    pub has_directory: bool,
    pub last_sign_in_at: Option<DateTime<Utc>>,
    /// When they last used Harbor.
    pub last_seen_at: Option<DateTime<Utc>>,
    pub added_at: DateTime<Utc>,
    /// Where they are signed in now.
    pub open_sessions: i64,
    /// Whether their last sign in showed a second step. Null when their directory did not say.
    pub two_step: Option<bool>,
    /// What went wrong with their password account.
    pub problem: Option<String>,
    /// The invitation to a password account, until they sign in for the first time.
    pub invitation: Option<StaffInvitation>,
    pub version: i32,
}

#[derive(Serialize, ToSchema)]
pub struct StaffInvitation {
    /// `sending`, `sent`, `ended` when the first password no longer works, or `not_sent` when `problem` says what happened.
    pub state: String,
    /// When the last one went out. Null when none did, and when Harbor did not write the day down yet.
    pub sent_at: Option<DateTime<Utc>>,
    /// How long the first password in it works.
    pub works_until: Option<DateTime<Utc>>,
    /// When it can be sent again, when AWS sends no more until then. Null otherwise.
    pub again_after: Option<DateTime<Utc>>,
}

/// How long the first password in an invitation works. The pool says the same.
pub(crate) const FIRST_PASSWORD_LASTS: TimeDelta = TimeDelta::days(7);
/// How often somebody can send one person the invitation again within an hour.
const AGAIN_AN_HOUR: usize = 3;

#[derive(FromRow)]
struct Row {
    id: Uuid,
    name: String,
    email: String,
    number: Option<String>,
    invited: bool,
    off: bool,
    last_sign_in_at: Option<DateTime<Utc>>,
    last_seen_at: Option<DateTime<Utc>>,
    added_at: DateTime<Utc>,
    open_sessions: i64,
    two_step: Option<bool>,
    problem: Option<String>,
    has_directory: bool,
    by_password: bool,
    sending: bool,
    invitation_sent_at: Option<DateTime<Utc>>,
    invitation_after: Option<DateTime<Utc>>,
    version: i32,
}

const ROW: &str = "SELECT u.id, u.name, u.email, u.number, u.invited_to IS NOT NULL AS invited, u.disabled_at IS NOT NULL AS off, u.last_sign_in_at,
    GREATEST(u.last_sign_in_at, (SELECT max(last_seen_at) FROM platform.staff_session WHERE staff_user_id = u.id)) AS last_seen_at, u.created_at AS added_at,
    (SELECT count(*) FROM platform.staff_session WHERE staff_user_id = u.id AND ended_at IS NULL AND expires_at > now()) AS open_sessions,
    (SELECT two_step FROM platform.staff_identity WHERE staff_user_id = u.id ORDER BY last_sign_in_at DESC LIMIT 1) AS two_step, u.problem, u.version,
    COALESCE(u.invited_to = 'password', false) AS by_password, COALESCE(u.invitation_asked = u.asked, false) AS sending, u.invitation_sent_at, u.invitation_after,
    EXISTS (SELECT 1 FROM platform.staff_identity i JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE i.staff_user_id = u.id AND p.on_at IS NOT NULL) AS has_directory
    FROM platform.staff_user u";

#[derive(FromRow)]
struct Held {
    #[sqlx(flatten)]
    counts: Counts,
    region_id: Option<Uuid>,
    by_group: bool,
}

/// Roles as they were given: one line for a role and the regions it is over, and one for each list of clubs a group gives.
fn as_given(held: &[Held], by_group: bool) -> Vec<Grant> {
    let mut all: Vec<Grant> = Vec::new();
    for h in held.iter().filter(|h| h.by_group == by_group) {
        let Counts { role_id, clubs } = h.counts.clone();
        let Some(region) = h.region_id else {
            let grant = Grant { role_id, clubs, regions: Some(vec![]) };
            if !all.contains(&grant) {
                all.push(grant);
            }
            continue;
        };
        // Every club and a region cannot be sent together, so they stay two lines here as well.
        match all.iter_mut().find(|g| g.role_id == role_id && g.clubs.is_some()) {
            Some(Grant { regions: Some(over), .. }) if over.contains(&region) => {}
            Some(Grant { regions: Some(over), .. }) => over.push(region),
            _ => all.push(Grant { role_id, clubs: Some(vec![]), regions: Some(vec![region]) }),
        }
    }
    all
}

async fn whole(db: &mut PgConnection, r: Row) -> Result<StaffMember> {
    let held: Vec<Held> = sqlx::query_as(
        "SELECT h.role_id, h.clubs, h.region_id, h.identity_id IS NOT NULL AS by_group FROM platform.staff_role h JOIN platform.role r ON r.id = h.role_id
         LEFT JOIN platform.region g ON g.id = h.region_id WHERE h.staff_user_id = $1 ORDER BY r.everything DESC, r.name, g.name NULLS FIRST",
    )
    .bind(r.id)
    .fetch_all(&mut *db)
    .await?;
    let ways = sqlx::query_as(
        "SELECT i.provider_id, COALESCE(p.name, 'Email and password') AS name, i.email FROM platform.staff_identity i
         LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE i.staff_user_id = $1 AND p.removed_at IS NULL ORDER BY i.created_at",
    )
    .bind(r.id)
    .fetch_all(db)
    .await?;
    let state = match () {
        () if r.off => "off",
        () if r.invited && r.last_sign_in_at.is_none() => "invited",
        () if held.is_empty() => "waiting",
        () => "active",
    };
    let works_until = r.invitation_sent_at.map(|at| at + FIRST_PASSWORD_LASTS);
    let invitation = (state == "invited" && r.by_password).then(|| StaffInvitation {
        state: match () {
            () if r.sending => "sending",
            () if r.problem.is_some() => "not_sent",
            () if works_until.is_some_and(|until| until <= Utc::now()) => "ended",
            () => "sent",
        }
        .into(),
        sent_at: r.invitation_sent_at,
        works_until,
        again_after: r.invitation_after.filter(|_| !r.sending && r.problem.is_some()),
    });
    Ok(StaffMember {
        id: r.id,
        name: r.name,
        email: r.email,
        number: r.number,
        state: state.into(),
        roles: as_given(&held, false),
        group_roles: as_given(&held, true),
        counts: held.into_iter().map(|h| h.counts).collect(),
        ways,
        has_directory: r.has_directory,
        last_sign_in_at: r.last_sign_in_at,
        last_seen_at: r.last_seen_at,
        added_at: r.added_at,
        open_sessions: r.open_sessions,
        two_step: r.two_step,
        problem: r.problem,
        invitation,
        version: r.version,
    })
}

async fn one(db: &mut PgConnection, id: Uuid, lock: bool) -> Result<StaffMember> {
    let sql = format!("{ROW} WHERE u.id = $1 AND NOT u.support {}", if lock { "FOR UPDATE OF u" } else { "" });
    let row = sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_optional(&mut *db).await?;
    whole(db, row.ok_or_else(|| Error::not_found("staff member"))?).await
}

/// Whether someone looks after this member of staff: someone waiting for a role, or with one at their clubs.
fn within(clubs: &Option<Vec<Uuid>>, s: &StaffMember) -> bool {
    let Some(mine) = clubs else { return true };
    s.counts.is_empty() || s.counts.iter().any(|h| h.clubs.as_ref().is_some_and(|c| c.iter().any(|c| mine.contains(c))))
}

/// The roles somebody has now, each with its clubs or none for every club, and their email. None when this caller does not look after them.
pub(crate) async fn known_as(db: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<Option<(Vec<(String, Option<Vec<String>>)>, String)>> {
    let Ok(clubs) = caller.clubs("staff.manage") else { return Ok(None) };
    let s = match one(&mut *db, id, false).await {
        Err(Error::Told(p)) if p.status == 404 => return Ok(None),
        s => s?,
    };
    if !within(&clubs, &s) {
        return Ok(None);
    }
    let sql = "SELECT (SELECT name FROM platform.role WHERE id = $1), (SELECT array_agg(name ORDER BY name) FROM platform.club WHERE id = ANY($2))";
    let mut roles = Vec::new();
    for c in &s.counts {
        let (role, at): (String, Option<Vec<String>>) = sqlx::query_as(sql).bind(c.role_id).bind(&c.clubs).fetch_one(&mut *db).await?;
        roles.push((role, c.clubs.is_some().then(|| at.unwrap_or_default())));
    }
    Ok(Some((roles, s.email)))
}

/// Reads what became of changes to password accounts, of these people or of everyone.
pub(crate) async fn settle(app: &App, ids: Option<&[Uuid]>) -> Result<()> {
    let waiting: Vec<(Uuid, Uuid, bool, bool)> = sqlx::query_as(
        "SELECT id, asked, updated_at < now() - interval '5 minutes', COALESCE(invitation_asked = asked, false) FROM platform.staff_user WHERE asked IS NOT NULL AND ($1::uuid[] IS NULL OR id = ANY($1))",
    )
    .bind(ids)
    .fetch_all(&app.pool)
    .await?;
    for (id, asked, late, invited) in waiting {
        let (problem, after) = match directory::answer_to(&app.files, asked).await? {
            Some(a) => a.trouble.map_or((None, None), |t| (Some(t.text), t.after)),
            None if late && invited => (Some(directory::UNSURE.into()), None),
            None if late => (Some("Their password account was not changed in time. Try again.".into()), None),
            None => continue,
        };
        // The day it was asked for, because the answer may be read much later. Somebody who came in needs no invitation.
        let sent = invited && problem.is_none();
        sqlx::query(
            "UPDATE platform.staff_user SET asked = NULL, problem = CASE WHEN $4 AND last_sign_in_at IS NOT NULL THEN NULL ELSE $3 END,
               invitation_sent_at = CASE WHEN $5 THEN $6 ELSE invitation_sent_at END,
               invitation_after = $7 WHERE id = $1 AND asked = $2",
        )
        .bind(id)
        .bind(asked)
        .bind(problem)
        .bind(invited)
        .bind(sent)
        .bind(asked_at(asked))
        .bind(after)
        .execute(&app.pool)
        .await?;
        directory::forget_answer(&app.files, asked).await?;
    }
    Ok(())
}

/// When a question was asked. Its id says so.
fn asked_at(question: Uuid) -> DateTime<Utc> {
    question.get_timestamp().and_then(|t| DateTime::from_timestamp(t.to_unix().0.cast_signed(), t.to_unix().1)).unwrap_or_else(Utc::now)
}

/// Everyone who can sign in, or could.
#[utoipa::path(get, path = "/v1/staff", operation_id = "listStaff", tag = "Administration", responses((status = 200, body = [StaffMember])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<StaffMember>>> {
    let clubs = caller.clubs("staff.manage")?;
    settle(&app, None).await?;
    let mut db = app.pool.acquire().await?;
    let rows: Vec<Row> = sqlx::query_as(crate::db::fixed(format!("{ROW} WHERE NOT u.support ORDER BY lower(u.name), u.id"))).fetch_all(&mut *db).await?;
    let mut all = Vec::with_capacity(rows.len());
    for row in rows {
        all.push(whole(&mut db, row).await?);
    }
    all.retain(|s| within(&clubs, s));
    Ok(Json(all))
}

/// One member of the staff.
#[utoipa::path(get, path = "/v1/staff/{id}", operation_id = "readStaff", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200, body = StaffMember), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<StaffMember>> {
    let clubs = caller.clubs("staff.manage")?;
    settle(&app, Some(&[id])).await?;
    let staff = one(&mut *app.pool.acquire().await?, id, false).await?;
    if within(&clubs, &staff) { Ok(Json(staff)) } else { Err(Error::not_found("staff member")) }
}

/// Whether this caller may give, or take, this role at these clubs. Gives its name.
pub async fn may_hand_out(db: &mut PgConnection, caller: &Caller, role: Uuid, clubs: Option<&[Uuid]>) -> Result<String> {
    let (name, everything, permissions): (String, bool, Vec<String>) =
        sqlx::query_as("SELECT name, everything, permissions FROM platform.role WHERE id = $1 FOR SHARE")
            .bind(role)
            .fetch_optional(db)
            .await?
            .ok_or_else(|| Error::invalid("roles", "There is no such role any more. Load the page again."))?;
    caller.may_give(everything, &permissions, clubs)?;
    Ok(name)
}

/// Whether somebody is there whom this caller may change. Nobody else is told that they exist.
pub async fn looked_after(db: &mut PgConnection, caller: &Caller, id: Uuid, change: bool) -> Result<()> {
    let clubs = caller.clubs("staff.manage")?;
    let s = one(&mut *db, id, change).await?;
    if change {
        may_change(db, caller, &s).await
    } else if within(&clubs, &s) {
        Ok(())
    } else {
        Err(Error::not_found("staff member"))
    }
}

/// Nobody changes someone who may do more than they may themselves.
async fn may_change(db: &mut PgConnection, caller: &Caller, s: &StaffMember) -> Result<()> {
    if !within(&caller.clubs("staff.manage")?, s) {
        return Err(Error::not_found("staff member"));
    }
    for h in &s.counts {
        may_hand_out(db, caller, h.role_id, h.clubs.as_deref()).await?;
    }
    Ok(())
}

/// Whether this caller may give all of these, at the clubs named and at those the regions have at this moment.
async fn may_give(db: &mut PgConnection, caller: &Caller, grants: &[Grant]) -> Result<()> {
    auth::hold_regions(db, false).await?;
    for g in grants {
        if !g.over().is_empty() && g.clubs.is_none() {
            return Err(Error::invalid("roles", "A role is for every club or over regions, not both. Send `clubs` as an empty list with regions."));
        }
        if g.over().is_empty() || g.clubs.as_ref().is_none_or(|c| !c.is_empty()) {
            may_hand_out(db, caller, g.role_id, g.clubs.as_deref()).await?;
        }
        for region in g.over() {
            let clubs = regions::clubs(db, *region, "roles").await?;
            may_hand_out(db, caller, g.role_id, Some(&clubs)).await?;
        }
    }
    Ok(())
}

/// Makes these all the roles somebody has by name.
async fn give(db: &mut PgConnection, staff: Uuid, grants: &[Grant]) -> Result<()> {
    auth::knows_regions(db).await?;
    let named: Vec<&Grant> = grants.iter().filter(|g| g.over().is_empty() || g.clubs.as_ref().is_none_or(|c| !c.is_empty())).collect();
    for g in &named {
        sqlx::query(
            "INSERT INTO platform.role_grant (staff_user_id, role_id, clubs) VALUES ($1, $2, $3) ON CONFLICT (staff_user_id, role_id) DO UPDATE SET clubs = excluded.clubs",
        )
        .bind(staff)
        .bind(g.role_id)
        .bind(&g.clubs)
        .execute(&mut *db)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(d) if d.is_check_violation() => Error::invalid("roles", "Choose at least one club for each role, or every club."),
            _ => e.into(),
        })?;
    }
    let kept: Vec<Uuid> = named.iter().map(|g| g.role_id).collect();
    sqlx::query("DELETE FROM platform.role_grant WHERE staff_user_id = $1 AND role_id <> ALL($2)").bind(staff).bind(kept).execute(&mut *db).await?;
    let (roles, over): (Vec<Uuid>, Vec<Uuid>) = grants.iter().flat_map(|g| g.over().iter().map(|r| (g.role_id, *r))).unzip();
    sqlx::query("DELETE FROM platform.role_over WHERE staff_user_id = $1 AND (role_id, region_id) NOT IN (SELECT * FROM unnest($2::uuid[], $3::uuid[]))")
        .bind(staff)
        .bind(&roles)
        .bind(&over)
        .execute(&mut *db)
        .await?;
    sqlx::query("INSERT INTO platform.role_over (staff_user_id, role_id, region_id) SELECT $1, * FROM unnest($2::uuid[], $3::uuid[]) ON CONFLICT DO NOTHING")
        .bind(staff)
        .bind(&roles)
        .bind(&over)
        .execute(db)
        .await?;
    Ok(())
}

/// Roles as the audit log keeps them: by name.
async fn named(db: &mut PgConnection, grants: &[Grant]) -> Result<Value> {
    let mut all = Vec::new();
    for g in grants {
        let (name,): (String,) = sqlx::query_as("SELECT name FROM platform.role WHERE id = $1").bind(g.role_id).fetch_one(&mut *db).await?;
        let clubs: Option<Vec<String>> = match &g.clubs {
            None => None,
            Some(c) => Some(sqlx::query_scalar("SELECT name FROM platform.club WHERE id = ANY($1) ORDER BY name").bind(c).fetch_all(&mut *db).await?),
        };
        let mut one = json!({ "role": name, "clubs": clubs });
        if !g.over().is_empty() {
            let over: Vec<String> =
                sqlx::query_scalar("SELECT name FROM platform.region WHERE id = ANY($1) ORDER BY name").bind(g.over()).fetch_all(&mut *db).await?;
            one["regions"] = json!(over);
        }
        all.push(one);
    }
    Ok(Value::Array(all))
}

/// A number of their own, or none.
fn numbered(number: &Option<String>) -> Result<Option<String>> {
    match number.as_deref().map(str::trim) {
        Some(n) if n.chars().count() > 40 => Err(Error::invalid("number", "This is longer than 40 characters.")),
        n => Ok(n.filter(|n| !n.is_empty()).map(Into::into)),
    }
}

fn taken_number() -> Error {
    Error::invalid("number", "Somebody else on the staff has this number.")
}

fn one_each(grants: &[Grant]) -> Result<()> {
    let twice = grants.iter().enumerate().any(|(n, g)| grants[..n].iter().any(|o| o.role_id == g.role_id));
    if twice { Err(Error::invalid("roles", "Name each role once, with all of its clubs.")) } else { Ok(()) }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewStaff {
    pub name: String,
    pub email: String,
    /// The number the club gives them.
    #[serde(default)]
    pub number: Option<String>,
    /// The one way they may come in the first time: `password`, the id of a provider, or `link` where links are used.
    pub way: String,
    #[serde(default)]
    pub roles: Vec<Grant>,
}

/// Invite someone.
#[utoipa::path(post, path = "/v1/staff", operation_id = "inviteStaff", tag = "Administration", request_body = NewStaff,
    responses((status = 201, body = StaffMember), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn invite(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewStaff>) -> Result<Answer> {
    caller.clubs("staff.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let (name, email) = (body.name.trim(), body.email.trim().to_lowercase());
    if name.is_empty() || name.len() > 200 {
        return Err(Error::invalid("name", "Give their name."));
    }
    if !crate::mail::good_address(&email) {
        return Err(Error::invalid("email", "That does not look like an email address."));
    }
    let number = numbered(&body.number)?;
    one_each(&body.roles)?;
    let mut c = match change::begin(&app, &caller, &headers, &body, "inviteStaff").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    may_give(&mut c.tx, &caller, &body.roles).await?;
    let (directory_only,): (bool,) = sqlx::query_as("SELECT directory_only FROM platform.sign_in_setting").fetch_one(&mut *c.tx).await?;
    if directory_only && matches!(body.way.as_str(), "link" | PASSWORD) {
        return Err(Error::invalid("way", "Staff sign in with the company directory only. Choose that."));
    }
    let invited_to = match body.way.as_str() {
        "link" if app.sign_in.links => None,
        PASSWORD if app.sign_in.password.is_some() => Some(PASSWORD.to_string()),
        way => {
            let on: Option<(Vec<String>,)> = match way.parse::<Uuid>() {
                Ok(id) => {
                    sqlx::query_as("SELECT domains FROM platform.sign_in_provider WHERE id = $1 AND on_at IS NOT NULL")
                        .bind(id)
                        .fetch_optional(&mut *c.tx)
                        .await?
                }
                Err(_) => None,
            };
            let (domains,) = on.ok_or_else(|| Error::invalid("way", "Choose one of the ways to sign in that are on."))?;
            if !domains.iter().any(|d| email.ends_with(&format!("@{d}"))) {
                return Err(Error::invalid("email", format!("That way to sign in is for addresses at {}.", domains.join(", "))));
            }
            Some(way.to_string())
        }
    };
    let id = Uuid::now_v7();
    let asked = (invited_to.as_deref() == Some(PASSWORD)).then(Uuid::now_v7);
    sqlx::query("INSERT INTO platform.staff_user (id, email, name, invited_to, asked, invitation_asked, number) VALUES ($1, $2, $3, $4, $5, $5, $6)")
        .bind(id)
        .bind(&email)
        .bind(name)
        .bind(&invited_to)
        .bind(asked)
        .bind(&number)
        .execute(&mut *c.tx)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(d) if d.constraint() == Some("staff_user_number") => taken_number(),
            Some(d) if d.is_unique_violation() => Error::conflict("Someone with that email is already here. Give them roles in the list."),
            _ => e.into(),
        })?;
    give(&mut c.tx, id, &body.roles).await?;
    let after = json!({ "name": name, "email": email, "number": number, "way": body.way, "roles": named(&mut c.tx, &body.roles).await? });
    audit(&mut c.tx, &caller.actor(), "staff.invited", ("staff_user", id), None, None, Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "staff.invited", ("staff_user", id), 1, json!({})).await?;
    let made = one(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    let answer = c.finish(&app, answer).await?;
    if let Some(asked) = asked {
        app.ask(asked, Question::Account { act: Act::Invite, username: email, name: name.into() }).await?;
    }
    Ok(answer)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct StaffChange {
    pub name: Option<String>,
    /// Empty takes it away.
    pub number: Option<String>,
    /// All the roles they should have from now on.
    pub roles: Option<Vec<Grant>>,
    /// True takes their access away at once, false gives it back.
    pub off: Option<bool>,
}

/// Change someone's roles, or take their access away.
#[utoipa::path(patch, path = "/v1/staff/{id}", operation_id = "changeStaff", tag = "Administration", request_body = StaffChange,
    params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = StaffMember), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<StaffChange>) -> Result<Answer> {
    caller.clubs("staff.manage")?;
    let me = caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    if caller.in_an_emergency() && (body.name.is_some() || body.roles.is_some() || body.off != Some(true)) {
        return Err(signs_out_only());
    }
    let expected = change::expected_version(&headers)?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, &body, expected), "changeStaff").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    auth::hold_administrators(&mut c.tx).await?;
    let was = one(&mut c.tx, id, true).await?;
    may_change(&mut c.tx, &caller, &was).await?;
    if was.version != expected {
        return Err(Error::stale());
    }
    // Or whoever has the emergency password could leave nobody who can stop them.
    if caller.in_an_emergency() && administrates(&mut c.tx, id).await? {
        return Err(signs_out_only());
    }
    if id == me && body.off == Some(true) {
        return Err(Error::conflict("You cannot take away your own access. Ask another administrator."));
    }
    let name = body.name.as_deref().map(str::trim).unwrap_or(&was.name).to_string();
    if name.is_empty() || name.len() > 200 {
        return Err(Error::invalid("name", "Give their name."));
    }
    let (mut before, mut after) = (json!({}), json!({}));
    if name != was.name {
        (before["name"], after["name"]) = (json!(was.name), json!(name));
    }
    let number = if body.number.is_some() { numbered(&body.number)? } else { was.number.clone() };
    if number != was.number {
        (before["number"], after["number"]) = (json!(was.number), json!(number));
    }
    if let Some(roles) = &body.roles {
        one_each(roles)?;
        // A program that knows nothing of regions would take these away without a word.
        if was.roles.iter().any(|g| !g.over().is_empty()) && roles.iter().any(|g| g.regions.is_none()) {
            return Err(Error::invalid("roles", "This person has a role over a region. Send `regions` with each role."));
        }
        let had = |role: Uuid, region: &Uuid| was.roles.iter().any(|g| g.role_id == role && g.over().contains(region));
        if id == me && roles.iter().any(|g| g.over().iter().any(|r| !had(g.role_id, r))) {
            return Err(Error::forbidden("Nobody gives themselves a role over a region. Ask someone else who runs these clubs."));
        }
        may_give(&mut c.tx, &caller, roles).await?;
        if roles.len() != was.roles.len() || !roles.iter().all(|g| was.roles.iter().any(|w| w.same(g))) {
            (before["roles"], after["roles"]) = (named(&mut c.tx, &was.roles).await?, named(&mut c.tx, roles).await?);
            give(&mut c.tx, id, roles).await?;
        }
    }
    let off = body.off.unwrap_or(was.state == "off");
    let turned = off != (was.state == "off");
    if turned {
        (before["access"], after["access"]) = (json!(off), json!(!off));
        if off {
            signin::end_all(&mut c.tx, id).await?;
        }
    }
    if before == json!({}) {
        let answer = Answer::new(StatusCode::OK, was.version, &was)?;
        return c.finish(&app, answer).await;
    }
    // Their password account is switched with them, so it cannot be used anywhere else either.
    let has_password = app.sign_in.password.is_some()
        && (was.ways.iter().any(|w| w.provider_id.is_none())
            || sqlx::query_scalar::<_, bool>("SELECT invited_to IS NOT DISTINCT FROM 'password' FROM platform.staff_user WHERE id = $1")
                .bind(id)
                .fetch_one(&mut *c.tx)
                .await?);
    let asked = (turned && has_password).then(Uuid::now_v7);
    sqlx::query(
        "UPDATE platform.staff_user SET name = $2, disabled_at = CASE WHEN $3 THEN COALESCE(disabled_at, now()) END, asked = COALESCE($4, asked), number = $5,
           version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&name)
    .bind(off)
    .bind(asked)
    .bind(&number)
    .execute(&mut *c.tx)
    .await
    .map_err(|e| match e.as_database_error() {
        Some(d) if d.constraint() == Some("staff_user_number") => taken_number(),
        _ => e.into(),
    })?;
    let action = match (turned, off) {
        (true, true) => "staff.off",
        (true, false) => "staff.on",
        _ => "staff.changed",
    };
    // Which of name, roles and access, and never what they were.
    let what: Vec<String> = after.as_object().into_iter().flat_map(|a| a.keys().cloned()).collect();
    audit(&mut c.tx, &caller.actor(), action, ("staff_user", id), None, Some(before), Some(after)).await?;
    event(&mut c.tx, &caller.actor(), action, ("staff_user", id), expected + 1, json!({ "changed": what })).await?;
    let now = one(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::OK, now.version, &now)?;
    let answer = c.finish(&app, answer).await?;
    if let Some(asked) = asked {
        let act = if off { Act::Off } else { Act::On };
        app.ask(asked, Question::Account { act, username: was.email, name }).await?;
    }
    Ok(answer)
}

fn signs_out_only() -> Error {
    Error::because(403, "emergency", "The emergency sign in can sign people out and turn off somebody who is not an administrator, and nothing else here.")
}

async fn administrates(db: &mut PgConnection, staff: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.administrator WHERE id = $1)").bind(staff).fetch_one(db).await?)
}

/// Sign someone out everywhere.
#[utoipa::path(delete, path = "/v1/staff/{id}/sessions", operation_id = "endStaffSessions", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200, body = StaffMember), (status = 404, body = Problem)))]
pub async fn sign_out(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.clubs("staff.manage")?;
    caller.person()?;
    let mut c = match change::begin(&app, &caller, &headers, &id, "endStaffSessions").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let was = one(&mut c.tx, id, true).await?;
    may_change(&mut c.tx, &caller, &was).await?;
    let ended = signin::end_all(&mut c.tx, id).await?;
    audit(&mut c.tx, &caller.actor(), "staff.signed_out", ("staff_user", id), None, None, Some(json!({ "sessions": ended }))).await?;
    let now = one(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::OK, now.version, &now)?;
    c.finish(&app, answer).await
}

/// For someone who lost their phone: the next sign in with their password sets up a new second step.
#[utoipa::path(post, path = "/v1/staff/{id}/second-step", operation_id = "resetSecondStep", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 202, body = StaffMember), (status = 409, body = Problem)))]
pub async fn second_step(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.clubs("staff.manage")?;
    let me = caller.person()?;
    caller.just_proved()?;
    let mut c = match change::begin(&app, &caller, &headers, &id, "resetSecondStep").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let was = one(&mut c.tx, id, true).await?;
    may_change(&mut c.tx, &caller, &was).await?;
    if id == me {
        return Err(Error::conflict("Someone else has to do this for you, after making sure it is you."));
    }
    if app.sign_in.password.is_none() || !was.ways.iter().any(|w| w.provider_id.is_none()) {
        return Err(Error::conflict("They sign in with a company directory, so their second step is looked after there."));
    }
    let (emergency,): (bool,) = sqlx::query_as("SELECT platform.needs_emergency() AND emergency_id IS NOT DISTINCT FROM $1 FROM platform.sign_in_setting")
        .bind(id)
        .fetch_one(&mut *c.tx)
        .await?;
    // Otherwise the one password that still opens Harbor would be guarded by another password.
    if emergency && (caller.came() != Some(auth::Came::Directory) || !caller.is_administrator()) {
        return Err(Error::because(403, "directory_needed", "This is the emergency administrator. Sign in with the company directory to do this."));
    }
    let asked = Uuid::now_v7();
    sqlx::query("UPDATE platform.staff_user SET asked = $2, updated_at = now() WHERE id = $1").bind(id).bind(asked).execute(&mut *c.tx).await?;
    signin::end_all(&mut c.tx, id).await?;
    audit(&mut c.tx, &caller.actor(), "staff.second_step_reset", ("staff_user", id), None, None, None).await?;
    if emergency {
        crate::sign_in_rule::used(&app, &mut c.tx, "second_step_reset", id, &caller.actor()).await?;
    }
    let now = one(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::ACCEPTED, now.version, &now)?;
    let answer = c.finish(&app, answer).await?;
    app.ask(asked, Question::Account { act: Act::NewSecondStep, username: was.email, name: String::new() }).await?;
    Ok(answer)
}

/// Send the invitation to a password account again, with a new first password. The one before it stops working. Only for somebody
/// who has not signed in yet, and at most three times in an hour. Only a person can do this.
#[utoipa::path(post, path = "/v1/staff/{id}/invitation", operation_id = "inviteStaffAgain", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 202, body = StaffMember), (status = 409, body = Problem)))]
pub async fn invite_again(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.clubs("staff.manage")?;
    caller.person()?;
    caller.just_proved()?;
    settle(&app, Some(&[id])).await?;
    let mut c = match change::begin(&app, &caller, &headers, &id, "inviteStaffAgain").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let was = one(&mut c.tx, id, true).await?;
    may_change(&mut c.tx, &caller, &was).await?;
    if was.state == "off" {
        return Err(Error::conflict("Their access is turned off. Turn it on first."));
    }
    if was.last_sign_in_at.is_some() {
        return Err(Error::conflict("They have already signed in, so they need no invitation."));
    }
    let Some(invitation) = was.invitation.as_ref().filter(|_| app.sign_in.password.is_some()) else {
        return Err(Error::conflict("They don't sign in with a password, so no email goes out. Send them the address of Harbor."));
    };
    if invitation.state == "sending" {
        return Err(Error::conflict("The last invitation is still on its way. Look again in a minute."));
    }
    let (directory_only, tries): (bool, Vec<DateTime<Utc>>) = sqlx::query_as(
        "SELECT (SELECT directory_only FROM platform.sign_in_setting), ARRAY(SELECT t FROM unnest(invitation_tries) t WHERE t > now() - interval '1 hour' ORDER BY t)
         FROM platform.staff_user WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *c.tx)
    .await?;
    if directory_only {
        return Err(Error::conflict("Staff sign in with the company directory only, so a password does not open Harbor."));
    }
    if tries.len() >= AGAIN_AN_HOUR {
        return Err(Error::conflict("This invitation was sent again three times within an hour. Wait a while before you send another."));
    }
    let asked = Uuid::now_v7();
    sqlx::query(
        "UPDATE platform.staff_user SET asked = $2, invitation_asked = $2, invitation_tries = $3 || now(), problem = NULL, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(asked)
    .bind(&tries)
    .execute(&mut *c.tx)
    .await?;
    audit(&mut c.tx, &caller.actor(), "staff.invited_again", ("staff_user", id), None, None, None).await?;
    let now = one(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::ACCEPTED, now.version, &now)?;
    let answer = c.finish(&app, answer).await?;
    app.ask(asked, Question::Account { act: Act::InviteAgain, username: was.email, name: was.name }).await?;
    Ok(answer)
}

// ------------------------------------------------------------------- roles

#[derive(Serialize, FromRow, ToSchema)]
pub struct Role {
    pub id: Uuid,
    pub name: String,
    pub about: String,
    /// Can do everything, and cannot be changed or removed.
    pub everything: bool,
    pub permissions: Vec<String>,
    /// New permissions Harbor suggests for it. Saving the role answers them, whether they are taken or not.
    pub offered: Vec<String>,
    /// Permissions Harbor suggests to take from it. The same answer settles these.
    pub offered_away: Vec<String>,
    /// Staff who hold it by name.
    pub people: i64,
    /// Directory groups that give it.
    pub groups: i64,
    /// Whether it counts only for someone who signed in with the company directory.
    pub needs_directory: bool,
    /// How many of those who hold it by name have no way in with a directory.
    pub without_directory: i64,
    pub version: i32,
}

#[derive(Serialize, ToSchema)]
pub struct Roles {
    pub roles: Vec<Role>,
    /// Every permission a role can have.
    pub permissions: Vec<String>,
    /// What saving a role adds to these permissions, because nobody can use them without seeing what they change.
    pub seen_with: Vec<SeenWith>,
}

#[derive(Serialize, ToSchema)]
pub struct SeenWith {
    pub permission: String,
    pub reads: Vec<String>,
}

const ROLE: &str =
    "SELECT r.id, r.name, r.about, r.everything, r.permissions, r.offered, r.offered_away, (SELECT count(*) FROM (SELECT staff_user_id FROM platform.role_grant WHERE role_id = r.id
      UNION SELECT staff_user_id FROM platform.role_over WHERE role_id = r.id) h) AS people,
    (SELECT count(*) FROM (SELECT provider_id, group_value FROM platform.group_rule WHERE role_id = r.id
      UNION SELECT provider_id, group_value FROM platform.group_over WHERE role_id = r.id) h) AS groups, r.needs_directory,
    (SELECT count(*) FROM platform.staff_user u WHERE u.disabled_at IS NULL AND EXISTS (SELECT 1 FROM platform.role_grant WHERE staff_user_id = u.id AND role_id = r.id
         UNION ALL SELECT 1 FROM platform.role_over WHERE staff_user_id = u.id AND role_id = r.id)
       AND NOT EXISTS (SELECT 1 FROM platform.staff_identity i JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE i.staff_user_id = u.id AND p.on_at IS NOT NULL)) AS without_directory,
    r.version FROM platform.role r";

async fn role(db: &mut PgConnection, id: Uuid, lock: bool) -> Result<Role> {
    let sql = format!("{ROLE} WHERE r.id = $1 {}", if lock { "FOR UPDATE OF r" } else { "" });
    sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("role"))
}

#[utoipa::path(get, path = "/v1/roles", operation_id = "listRoles", tag = "Administration", responses((status = 200, body = Roles)))]
pub async fn roles(State(app): State<App>, caller: Caller) -> Result<Json<Roles>> {
    caller.clubs("staff.manage")?;
    let roles = sqlx::query_as(crate::db::fixed(format!("{ROLE} ORDER BY r.everything DESC, r.created_at, r.name"))).fetch_all(&app.pool).await?;
    let words = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let seen_with = auth::SEEN_WITH.iter().map(|(p, reads)| SeenWith { permission: p.to_string(), reads: words(reads) }).collect();
    Ok(Json(Roles { roles, permissions: words(PERMISSIONS), seen_with }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RoleTerms {
    pub name: String,
    #[serde(default)]
    pub about: String,
    /// What `seen_with` names for them is added when it is missing.
    pub permissions: Vec<String>,
}

fn role_admin(caller: &Caller, body: Option<&mut RoleTerms>) -> Result<()> {
    // A role reaches every club, so this takes someone who looks after staff at all of them.
    caller.need("staff.manage")?;
    caller.person()?;
    caller.just_proved()?;
    if let Some(body) = body {
        body.name = body.name.trim().into();
        body.about = body.about.trim().into();
        let reads: Vec<String> = body.permissions.iter().flat_map(|p| auth::seen_with(p)).map(|p| p.to_string()).collect();
        body.permissions.extend(reads);
        body.permissions.sort();
        body.permissions.dedup();
        if body.name.is_empty() || body.name.len() > 80 {
            return Err(Error::invalid("name", "Give the role a name of up to 80 characters."));
        }
        auth::known(&body.permissions)?;
        if body.permissions.is_empty() {
            return Err(Error::invalid("permissions", "Choose at least one thing this role can do."));
        }
        caller.may_give(false, &body.permissions, None)?;
    }
    Ok(())
}

fn same_name(e: sqlx::Error) -> Error {
    match e.as_database_error() {
        Some(d) if d.is_unique_violation() => Error::Told(Box::new(Problem {
            kind: "conflict".into(),
            status: 409,
            detail: "There is already a role with that name.".into(),
            field: Some("name".into()),
            blocked_by: None,
        })),
        Some(d) if d.is_foreign_key_violation() => Error::conflict("People or groups still have this role. Give them another one first."),
        _ => e.into(),
    }
}

#[utoipa::path(post, path = "/v1/roles", operation_id = "addRole", tag = "Administration", request_body = RoleTerms,
    responses((status = 201, body = Role), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn add_role(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<RoleTerms>) -> Result<Answer> {
    role_admin(&caller, None)?;
    let Json(mut body) = body?;
    role_admin(&caller, Some(&mut body))?;
    let mut c = match change::begin(&app, &caller, &headers, &body, "addRole").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.role (id, name, about, permissions) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(&body.name)
        .bind(&body.about)
        .bind(&body.permissions)
        .execute(&mut *c.tx)
        .await
        .map_err(same_name)?;
    audit(&mut c.tx, &caller.actor(), "role.added", ("role", id), None, None, Some(serde_json::to_value(&body)?)).await?;
    event(&mut c.tx, &caller.actor(), "role.added", ("role", id), 1, json!({})).await?;
    let made = role(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    c.finish(&app, answer).await
}

/// Change a role. Everyone who has it can do the new things, and no longer the old, from their next click.
#[utoipa::path(put, path = "/v1/roles/{id}", operation_id = "changeRole", tag = "Administration", request_body = RoleTerms,
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), responses((status = 200, body = Role), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn change_role(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RoleTerms>) -> Result<Answer> {
    role_admin(&caller, None)?;
    let Json(mut body) = body?;
    role_admin(&caller, Some(&mut body))?;
    let expected = change::expected_version(&headers)?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, &body, expected), "changeRole").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let was = role(&mut c.tx, id, true).await?;
    if was.everything {
        return Err(Error::conflict("This role can always do everything. Make a new role for anything less."));
    }
    caller.may_give(false, &was.permissions, None)?;
    if was.version != expected {
        return Err(Error::stale());
    }
    sqlx::query("UPDATE platform.role SET name = $2, about = $3, permissions = $4, offered = '{}', offered_away = '{}', version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&body.name)
        .bind(&body.about)
        .bind(&body.permissions)
        .execute(&mut *c.tx)
        .await
        .map_err(same_name)?;
    let before = json!({ "name": was.name, "about": was.about, "permissions": was.permissions });
    audit(&mut c.tx, &caller.actor(), "role.changed", ("role", id), None, Some(before), Some(serde_json::to_value(&body)?)).await?;
    event(&mut c.tx, &caller.actor(), "role.changed", ("role", id), expected + 1, json!({})).await?;
    let now = role(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::OK, now.version, &now)?;
    c.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RoleDirectory {
    /// True makes the role count only for someone who signed in with the company directory.
    pub needs_directory: bool,
}

/// Say whether a role needs the company directory. Someone who came in another way keeps their other roles. Only a person can.
#[utoipa::path(put, path = "/v1/roles/{id}/directory", operation_id = "changeRoleDirectory", tag = "Administration", request_body = RoleDirectory,
    params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = Role), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn role_directory(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RoleDirectory>) -> Result<Answer> {
    role_admin(&caller, None)?;
    let Json(body) = body?;
    if caller.in_an_emergency() && body.needs_directory {
        return Err(crate::sign_in_rule::not_in_an_emergency());
    }
    let expected = change::expected_version(&headers)?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, &body, expected), "changeRoleDirectory").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    auth::hold_administrators(&mut c.tx).await?;
    let was = role(&mut c.tx, id, true).await?;
    caller.may_give(was.everything, &was.permissions, None)?;
    if was.version != expected {
        return Err(Error::stale());
    }
    if was.needs_directory == body.needs_directory {
        return c.finish(&app, Answer::new(StatusCode::OK, was.version, &was)?).await;
    }
    let (directory, emergency): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.sign_in_provider WHERE on_at IS NOT NULL), emergency_id IS NOT NULL FROM platform.sign_in_setting",
    )
    .fetch_one(&mut *c.tx)
    .await?;
    if body.needs_directory && !directory {
        return Err(Error::conflict("Connect a company directory and turn it on first."));
    }
    if body.needs_directory && was.everything {
        if caller.came() != Some(auth::Came::Directory) {
            return Err(Error::because(403, "directory_needed", "Sign in with the company directory to change this."));
        }
        if !emergency {
            return Err(Error::conflict("Name an emergency administrator under Sign-in first, for the day the directory does not work."));
        }
    }
    sqlx::query("UPDATE platform.role SET needs_directory = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(body.needs_directory)
        .execute(&mut *c.tx)
        .await?;
    let before = json!({ "name": was.name, "needs_directory": was.needs_directory });
    let after = json!({ "name": was.name, "needs_directory": body.needs_directory });
    audit(&mut c.tx, &caller.actor(), "role.directory_changed", ("role", id), None, Some(before), Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "role.changed", ("role", id), expected + 1, json!({})).await?;
    if caller.in_an_emergency() {
        crate::sign_in_rule::used(&app, &mut c.tx, "rule_off", caller.id(), &caller.actor()).await?;
    }
    let now = role(&mut c.tx, id, false).await?;
    let answer = Answer::new(StatusCode::OK, now.version, &now)?;
    c.finish(&app, answer).await
}

/// Remove a role nobody has.
#[utoipa::path(delete, path = "/v1/roles/{id}", operation_id = "removeRole", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200), (status = 409, body = Problem)))]
pub async fn remove_role(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    role_admin(&caller, None)?;
    let mut c = match change::begin(&app, &caller, &headers, &id, "removeRole").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let was = role(&mut c.tx, id, true).await?;
    if was.everything {
        return Err(Error::conflict("Harbor always keeps the role that can do everything."));
    }
    caller.may_give(false, &was.permissions, None)?;
    sqlx::query("DELETE FROM platform.role WHERE id = $1").bind(id).execute(&mut *c.tx).await.map_err(same_name)?;
    audit(&mut c.tx, &caller.actor(), "role.removed", ("role", id), None, Some(json!({ "name": was.name, "permissions": was.permissions })), None).await?;
    event(&mut c.tx, &caller.actor(), "role.removed", ("role", id), was.version + 1, json!({})).await?;
    c.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await
}
