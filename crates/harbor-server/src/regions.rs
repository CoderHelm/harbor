//! Regions: clubs grouped for finding, for numbers, and for roles. A club moving between them changes who may do what there.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{self, Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::lists::{self, Choice, ChoiceList, Seek};
use crate::mail::{self, Mail};
use crate::staff_find::ClubName;

/// So many lines of one email.
const TOLD: usize = 30;

/// The clubs of a region that is there. `field` is where the caller named it.
pub async fn clubs(db: &mut PgConnection, region: Uuid, field: &str) -> Result<Vec<Uuid>> {
    let found: Option<Vec<Uuid>> =
        sqlx::query_scalar("SELECT platform.region_clubs(id) FROM platform.region WHERE id = $1").bind(region).fetch_optional(db).await?;
    found.ok_or_else(|| Error::invalid(field, "There is no such region any more. Load the page again."))
}

pub async fn name(db: &mut PgConnection, region: Option<Uuid>) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT name FROM platform.region WHERE id = $1").bind(region).fetch_optional(db).await?)
}

/// Every change of a region can change what people may do at its clubs.
fn decides(caller: &Caller) -> Result<()> {
    caller.need("settings.manage")?;
    caller.need("staff.manage")?;
    caller.person().map(drop)
}

fn clean(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(Error::invalid("name", "Give it a name of up to 80 characters."));
    }
    Ok(name)
}

fn refused(e: sqlx::Error) -> Error {
    let Some(d) = e.as_database_error() else { return e.into() };
    match d.constraint() {
        Some("region_name") => Error::invalid("name", "There is already a region with that name."),
        Some("region_depth") => Error::invalid("inside", "A region cannot lie inside itself, and regions lie at most four deep."),
        _ if d.is_check_violation() => Error::invalid("clubs", "One of these clubs is not there any more. Load the page again."),
        _ if d.is_foreign_key_violation() => Error::invalid("inside", "There is no such region any more. Load the page again."),
        _ => e.into(),
    }
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Region {
    pub id: Uuid,
    pub name: String,
    /// The region it lies in, when you see that one.
    pub inside: Option<Uuid>,
    /// Its own clubs that you see. Those of the regions inside it are not among them.
    pub clubs: Vec<Uuid>,
    /// How many clubs you see in it, with those of the regions inside it.
    pub club_count: i64,
    /// False when there are clubs in it that you do not see. Numbers are then about your clubs in it.
    pub whole: bool,
    pub version: i32,
}

/// `$1` is the clubs the caller sees, and null for every club.
const SEEN: &str = "SELECT r.id, r.name, r.version, CASE WHEN $1::uuid[] IS NULL OR platform.region_clubs(r.inside) && $1 THEN r.inside END AS inside,
      ARRAY(SELECT x.club_id FROM platform.club_region x JOIN platform.club c ON c.id = x.club_id WHERE x.region_id = r.id AND ($1 IS NULL OR c.id = ANY($1))
        ORDER BY c.name, c.id) AS clubs,
      (SELECT count(*) FROM unnest(a.clubs) c WHERE $1 IS NULL OR c = ANY($1)) AS club_count, $1 IS NULL OR a.clubs <@ $1 AS whole
    FROM platform.region r CROSS JOIN LATERAL (SELECT platform.region_clubs(r.id) AS clubs) a WHERE ($1 IS NULL OR a.clubs && $1)";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<Region> {
    let row = sqlx::query_as(crate::db::fixed(format!("{SEEN} AND r.id = $2"))).bind(None::<Vec<Uuid>>).bind(id).fetch_optional(db).await?;
    row.ok_or_else(|| Error::not_found("region"))
}

/// The regions with a club you may do anything in.
#[utoipa::path(get, path = "/v1/regions", operation_id = "listRegions", tag = "Clubs", responses((status = 200, body = [Region])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Region>>> {
    let sql = format!("{SEEN} ORDER BY lower(r.name), r.id");
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(caller.any_clubs()).fetch_all(&app.pool).await?))
}

/// Find a region to choose.
#[utoipa::path(get, path = "/v1/find/regions", operation_id = "findRegions", tag = "Clubs", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    let mine = caller.any_clubs();
    let at = lists::scope(&mut *app.pool.acquire().await?, q.scope.as_deref(), mine.as_deref()).await?;
    let sql = format!(
        "SELECT s.id, s.name, NULL::text AS number, CASE s.club_count WHEN 1 THEN '1 club' ELSE s.club_count || ' clubs' END AS detail, NULL::text AS state,
           NULL::text AS problem, NULL::text AS \"group\", true AS can, false AS asks_reason
         FROM ({SEEN}) s WHERE ($2::uuid[] IS NULL OR s.id = ANY($2)) AND lower(s.name) LIKE ALL ($3::text[])
           AND ($4::uuid[] IS NULL OR platform.region_clubs(s.id) && $4)
         ORDER BY lower(s.name) LIKE ltrim($3[1], '%') DESC NULLS LAST, lower(s.name), s.id LIMIT $5"
    );
    let rows: Vec<Choice> =
        sqlx::query_as(crate::db::fixed(sql)).bind(mine).bind(q.ids()?).bind(q.words()).bind(at).bind(q.limit() + 1).fetch_all(&app.pool).await?;
    Ok(Json(ChoiceList::new(rows, q.limit())))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRegion {
    pub name: String,
    /// The region it lies in.
    #[serde(default)]
    pub inside: Option<Uuid>,
}

/// Add a region. It has no clubs yet, so nobody can do more because of it.
#[utoipa::path(post, path = "/v1/regions", operation_id = "addRegion", tag = "Clubs", request_body = NewRegion,
    responses((status = 201, body = Region), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewRegion>) -> Result<Answer> {
    decides(&caller)?;
    caller.just_proved()?;
    let Json(body) = body?;
    let name = clean(&body.name)?;
    let mut c = begin_change!(app, caller, headers, body, "addRegion");
    auth::hold_regions(&mut c.tx, true).await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.region (id, name, inside) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(name)
        .bind(body.inside)
        .execute(&mut *c.tx)
        .await
        .map_err(refused)?;
    let after = as_told(&mut c.tx, id).await?;
    audit(&mut c.tx, &caller.actor(), "region.added", ("region", id), None, None, Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "region.added", ("region", id), 1, json!({})).await?;
    let made = one(&mut c.tx, id).await?;
    c.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RegionTerms {
    pub name: String,
    /// The region it lies in. Null for none.
    pub inside: Option<Uuid>,
    /// All the clubs it should have itself. One that is in another region leaves that one.
    pub clubs: Vec<Uuid>,
    /// What the look at this change answered as `seen`. Needed when somebody gains or loses a role at a club.
    #[serde(default)]
    pub seen: Option<String>,
}

/// Somebody, or a directory group, and the clubs a role begins or stops to count at.
#[derive(Serialize, ToSchema)]
pub struct RoleReach {
    /// Null for a group.
    pub staff_id: Option<Uuid>,
    /// The name of the person or of the group.
    pub name: String,
    pub role: String,
    pub clubs: Vec<ClubName>,
    /// Whether they cannot sign in now.
    pub off: bool,
}

#[derive(Serialize, ToSchema)]
pub struct RegionEffect {
    pub gains: Vec<RoleReach>,
    pub loses: Vec<RoleReach>,
    /// Send this with the change. It stands for exactly these lists.
    pub seen: String,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, FromRow)]
struct Holder {
    name: String,
    staff_id: Option<Uuid>,
    provider_id: Option<Uuid>,
    group_value: Option<String>,
    role_id: Uuid,
    off: bool,
}

#[derive(FromRow)]
struct Reached {
    #[sqlx(flatten)]
    holder: Holder,
    clubs: Vec<Uuid>,
}

type Reach = BTreeMap<Holder, BTreeSet<Uuid>>;

/// Where the roles count of everybody, and of every directory group, who has one over a region. All their roles are in it:
/// whoever has the same one at a club by another way neither gains nor loses it there.
async fn reach(db: &mut PgConnection) -> Result<Reach> {
    let rows: Vec<Reached> = sqlx::query_as(
        "SELECT u.name, u.id AS staff_id, NULL::uuid AS provider_id, NULL::text AS group_value, h.role_id, u.disabled_at IS NOT NULL AS off, array_agg(DISTINCT c.id) AS clubs
         FROM platform.staff_role h JOIN platform.staff_user u ON u.id = h.staff_user_id JOIN platform.club c ON h.clubs IS NULL OR c.id = ANY(h.clubs)
         WHERE u.id IN (SELECT staff_user_id FROM platform.role_over) GROUP BY u.id, h.role_id
         UNION ALL
         SELECT n.name, NULL, n.provider_id, n.group_value, h.role_id, p.on_at IS NULL, array_agg(DISTINCT c.id)
         FROM (SELECT provider_id, group_value, max(coalesce(nullif(label, ''), group_value)) AS name FROM platform.group_over GROUP BY 1, 2) n
         JOIN platform.sign_in_provider p ON p.id = n.provider_id
         JOIN (SELECT provider_id, group_value, role_id, clubs FROM platform.group_rule
           UNION ALL SELECT provider_id, group_value, role_id, platform.region_clubs(region_id) FROM platform.group_over) h USING (provider_id, group_value)
         JOIN platform.club c ON h.clubs IS NULL OR c.id = ANY(h.clubs) GROUP BY n.name, n.provider_id, n.group_value, h.role_id, p.on_at",
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.holder, r.clubs.into_iter().collect())).collect())
}

/// What `more` has that `less` has not.
fn beyond(more: &Reach, less: &Reach) -> Vec<(Holder, Vec<Uuid>)> {
    let left = |(holder, clubs): (&Holder, &BTreeSet<Uuid>)| {
        let clubs: Vec<Uuid> = clubs.iter().filter(|c| !less.get(holder).is_some_and(|l| l.contains(c))).copied().collect();
        (!clubs.is_empty()).then(|| (holder.clone(), clubs))
    };
    more.iter().filter_map(left).collect()
}

/// What a change of a region did to the roles over it, and the names to tell it with.
struct Moved {
    gains: Vec<(Holder, Vec<Uuid>)>,
    loses: Vec<(Holder, Vec<Uuid>)>,
    roles: HashMap<Uuid, String>,
    clubs: HashMap<Uuid, String>,
}

impl Moved {
    fn names(&self, clubs: &[Uuid]) -> Vec<ClubName> {
        let mut all: Vec<ClubName> = clubs.iter().map(|id| ClubName { id: *id, name: self.clubs.get(id).cloned().unwrap_or_default() }).collect();
        all.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        all
    }

    fn role(&self, holder: &Holder) -> String {
        self.roles.get(&holder.role_id).cloned().unwrap_or_default()
    }

    fn effect(&self) -> Result<RegionEffect> {
        let told = |all: &[(Holder, Vec<Uuid>)]| -> Vec<RoleReach> {
            let one = |(h, clubs): &(Holder, Vec<Uuid>)| RoleReach {
                staff_id: h.staff_id,
                name: h.name.clone(),
                role: self.role(h),
                clubs: self.names(clubs),
                off: h.off,
            };
            all.iter().map(one).collect()
        };
        let marked = |all: &[(Holder, Vec<Uuid>)]| -> Vec<Value> {
            all.iter().map(|(h, clubs)| json!([h.staff_id, h.provider_id, h.group_value, h.role_id, clubs])).collect()
        };
        let mut seen = auth::hash(&serde_json::to_string(&(marked(&self.gains), marked(&self.loses)))?);
        seen.truncate(24);
        Ok(RegionEffect { gains: told(&self.gains), loses: told(&self.loses), seen })
    }

    /// The clubs somebody gained a role at who can use it.
    fn gained(&self) -> Vec<Uuid> {
        self.gains.iter().filter(|(h, _)| !h.off).flat_map(|(_, clubs)| clubs).copied().collect::<BTreeSet<_>>().into_iter().collect()
    }

    fn audits(&self) -> impl Iterator<Item = (&Holder, &[Uuid], bool)> {
        self.gains.iter().map(|(h, c)| (h, c.as_slice(), true)).chain(self.loses.iter().map(|(h, c)| (h, c.as_slice(), false)))
    }
}

/// A region as the audit log keeps it: by name.
async fn as_told(db: &mut PgConnection, id: Uuid) -> Result<Value> {
    let (name, inside, clubs): (String, Option<String>, Vec<String>) = sqlx::query_as(
        "SELECT r.name, (SELECT name FROM platform.region WHERE id = r.inside),
           ARRAY(SELECT c.name FROM platform.club_region x JOIN platform.club c ON c.id = x.club_id WHERE x.region_id = r.id ORDER BY c.name)
         FROM platform.region r WHERE r.id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    Ok(json!({ "name": name, "inside": inside, "clubs": clubs }))
}

/// Makes the change. Whoever makes it must be able to give, and take, each role that begins or stops to count at a club.
async fn apply(db: &mut PgConnection, caller: &Caller, id: Uuid, body: &RegionTerms) -> Result<Moved> {
    let name = clean(&body.name)?;
    let before = reach(db).await?;
    sqlx::query("UPDATE platform.region SET version = version + 1, updated_at = now() WHERE id IN (SELECT region_id FROM platform.club_region WHERE club_id = ANY($2) AND region_id <> $1)")
        .bind(id)
        .bind(&body.clubs)
        .execute(&mut *db)
        .await?;
    let there = sqlx::query("UPDATE platform.region SET name = $2, inside = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(name)
        .bind(body.inside)
        .execute(&mut *db)
        .await
        .map_err(refused)?
        .rows_affected();
    if there == 0 {
        return Err(Error::not_found("region"));
    }
    sqlx::query("DELETE FROM platform.club_region WHERE region_id = $1 AND club_id <> ALL($2)").bind(id).bind(&body.clubs).execute(&mut *db).await?;
    sqlx::query(
        "INSERT INTO platform.club_region (club_id, region_id) SELECT DISTINCT c, $1::uuid FROM unnest($2::uuid[]) c
         ON CONFLICT (club_id) DO UPDATE SET region_id = excluded.region_id WHERE platform.club_region.region_id <> excluded.region_id",
    )
    .bind(id)
    .bind(&body.clubs)
    .execute(&mut *db)
    .await
    .map_err(refused)?;
    let after = reach(db).await?;
    let (gains, loses) = (beyond(&after, &before), beyond(&before, &after));
    let ids: BTreeSet<Uuid> = gains.iter().chain(&loses).map(|(h, _)| h.role_id).collect();
    let roles: Vec<(Uuid, String, bool, Vec<String>)> =
        sqlx::query_as("SELECT id, name, everything, permissions FROM platform.role WHERE id = ANY($1) FOR SHARE")
            .bind(ids.into_iter().collect::<Vec<_>>())
            .fetch_all(&mut *db)
            .await?;
    for (role, _, everything, permissions) in &roles {
        for (_, clubs) in gains.iter().chain(&loses).filter(|(h, _)| h.role_id == *role) {
            caller.may_give(*everything, permissions, Some(clubs))?;
        }
    }
    let clubs: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM platform.club").fetch_all(db).await?;
    Ok(Moved { gains, loses, roles: roles.into_iter().map(|r| (r.0, r.1)).collect(), clubs: clubs.into_iter().collect() })
}

/// See who would gain and who would lose a role at which club, before a region is changed. Nothing is saved.
#[utoipa::path(post, path = "/v1/regions/{id}/look", operation_id = "lookAtRegionChange", tag = "Clubs", request_body = RegionTerms, params(("id" = Uuid, Path)),
    responses((status = 200, body = RegionEffect), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn look(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<RegionTerms>) -> Result<Json<RegionEffect>> {
    decides(&caller)?;
    let Json(body) = body?;
    let mut tx = app.pool.begin().await?;
    crate::db::not_long(&mut tx).await?;
    auth::hold_regions(&mut tx, true).await?;
    let effect = apply(&mut tx, &caller, id, &body).await?.effect()?;
    tx.rollback().await?;
    Ok(Json(effect))
}

/// Change a region: its name, the region it lies in, and its clubs. Roles over it count at the new clubs, and no longer at the old, from the next request on.
#[utoipa::path(put, path = "/v1/regions/{id}", operation_id = "changeRegion", tag = "Clubs", request_body = RegionTerms,
    params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = Region), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RegionTerms>) -> Result<Answer> {
    decides(&caller)?;
    caller.just_proved()?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let mut c = begin_change!(app, caller, headers, (id, &body, expected), "changeRegion");
    crate::db::not_long(&mut c.tx).await?;
    auth::hold_regions(&mut c.tx, true).await?;
    if one(&mut c.tx, id).await?.version != expected {
        return Err(Error::stale());
    }
    let was = as_told(&mut c.tx, id).await?;
    let moved = apply(&mut c.tx, &caller, id, &body).await?;
    let effect = moved.effect()?;
    if !(effect.gains.is_empty() && effect.loses.is_empty()) && body.seen.as_deref() != Some(&effect.seen) {
        return Err(Error::because(
            409,
            "look_first",
            "This changes what people may do, and that is not what was looked at. Look at it again before you save it.",
        ));
    }
    let now = as_told(&mut c.tx, id).await?;
    let actor = caller.actor();
    audit(&mut c.tx, &actor, "region.changed", ("region", id), None, Some(was), Some(now.clone())).await?;
    for (holder, clubs, gained) in moved.audits() {
        let clubs: Vec<String> = moved.names(clubs).into_iter().map(|c| c.name).collect();
        let told = json!({ "role": moved.role(holder), "group": holder.group_value.as_ref().map(|_| &holder.name), "clubs": clubs, "region": now["name"] });
        let (subject, action) = match (holder.staff_id, holder.provider_id) {
            (Some(staff), _) => (("staff_user", staff), if gained { "staff.gained_clubs" } else { "staff.lost_clubs" }),
            (_, provider) => (("sign_in_provider", provider.unwrap_or_default()), if gained { "group_rule.gained_clubs" } else { "group_rule.lost_clubs" }),
        };
        let (before, after) = if gained { (None, Some(told)) } else { (Some(told), None) };
        audit(&mut c.tx, &actor, action, subject, None, before, after).await?;
    }
    event(&mut c.tx, &actor, "region.changed", ("region", id), expected + 1, json!({})).await?;
    let letters = letters(&mut c.tx, &caller, &moved, now["name"].as_str().unwrap_or_default()).await?;
    let made = one(&mut c.tx, id).await?;
    let answer = c.finish(&app, Answer::new(StatusCode::OK, made.version, &made)?).await?;
    for letter in &letters {
        if let Err(e) = mail::send(&app.files, letter).await {
            tracing::error!(error = %format!("{e:#}"), "somebody who looks after staff was not told that a role reaches new clubs");
        }
    }
    Ok(answer)
}

/// One email for each person who looks after staff over a region that gained a club, but not for whoever did it.
/// It names only clubs where the reader looks after staff.
async fn letters(db: &mut PgConnection, caller: &Caller, moved: &Moved, region: &str) -> Result<Vec<Mail>> {
    let gained = moved.gained();
    if gained.is_empty() {
        return Ok(vec![]);
    }
    let readers: Vec<(String, Vec<Uuid>)> = sqlx::query_as(
        "SELECT u.email, array_agg(DISTINCT c) FROM platform.staff_role h JOIN platform.role r ON r.id = h.role_id JOIN platform.staff_user u ON u.id = h.staff_user_id
           CROSS JOIN LATERAL unnest(h.clubs) c
         WHERE h.region_id IS NOT NULL AND (r.everything OR 'staff.manage' = ANY(r.permissions)) AND u.disabled_at IS NULL AND NOT u.support AND u.id <> $1 AND c = ANY($2)
         GROUP BY u.id ORDER BY u.id",
    )
    .bind(caller.id())
    .bind(&gained)
    .fetch_all(db)
    .await?;
    let by = caller.actor()["name"].as_str().unwrap_or("Somebody").to_string();
    let mut all = Vec::new();
    for (to, theirs) in readers {
        let mut lines = Vec::new();
        for (holder, clubs) in moved.gains.iter().filter(|(h, _)| !h.off) {
            let clubs: Vec<Uuid> = clubs.iter().filter(|c| theirs.contains(c)).copied().collect();
            if !clubs.is_empty() {
                let clubs: Vec<String> = moved.names(&clubs).into_iter().map(|c| c.name).collect();
                let who = if holder.staff_id.is_some() { holder.name.clone() } else { format!("Everyone in {}", holder.name) };
                lines.push(format!("{who}: {} at {}", moved.role(holder), clubs.join(", ")));
            }
        }
        let more = lines.len().saturating_sub(TOLD);
        lines.truncate(TOLD);
        if more > 0 {
            lines.push(format!("And {more} more. All of them are in Activity."));
        }
        let text = format!("{by} changed the region {region}. These roles now count at more clubs:\n\n{}\n", lines.join("\n"));
        all.push(Mail { to, subject: format!("New clubs in {region}"), text });
    }
    Ok(all)
}

/// Remove a region that has no clubs, no regions inside it and no roles over it.
#[utoipa::path(delete, path = "/v1/regions/{id}", operation_id = "removeRegion", tag = "Clubs", params(("id" = Uuid, Path)),
    responses((status = 200), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    decides(&caller)?;
    caller.just_proved()?;
    let mut c = begin_change!(app, caller, headers, id, "removeRegion");
    auth::hold_regions(&mut c.tx, true).await?;
    let was = one(&mut c.tx, id).await?;
    sqlx::query("DELETE FROM platform.region WHERE id = $1").bind(id).execute(&mut *c.tx).await.map_err(|e| match e.as_database_error() {
        Some(d) if d.is_foreign_key_violation() => {
            Error::conflict("There are still clubs or regions in it, or people or groups with a role over it. Move those first.")
        }
        _ => e.into(),
    })?;
    audit(&mut c.tx, &caller.actor(), "region.removed", ("region", id), None, Some(json!({ "name": was.name })), None).await?;
    event(&mut c.tx, &caller.actor(), "region.removed", ("region", id), was.version + 1, json!({})).await?;
    c.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await
}
