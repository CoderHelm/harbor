//! Finding members of staff among thousands: a page of the list, and the picker.

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, PERMISSIONS};
use crate::error::{Problem, Result};
use crate::lists::{self, Ask, Choice, ChoiceList, Field, Holds, List, ListMarks, ListPlace, Seek};
use crate::sign_in_rule::left_out;
use crate::staff::{self, StaffWay};

/// Holds for whoever has signed in with a directory that is on.
macro_rules! in_directory {
    () => {
        "EXISTS (SELECT 1 FROM platform.staff_identity i JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE i.staff_user_id = r.id AND p.on_at IS NOT NULL)"
    };
}

pub(crate) static STAFF: List = List {
    name: "staff",
    from: "platform.staff_user r
      JOIN LATERAL (SELECT CASE WHEN r.disabled_at IS NOT NULL THEN 'off' WHEN r.invited_to IS NOT NULL AND r.last_sign_in_at IS NULL THEN 'invited'
          WHEN NOT EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id) THEN 'waiting' ELSE 'active' END AS state,
        GREATEST(r.last_sign_in_at, (SELECT max(last_seen_at) FROM platform.staff_session WHERE staff_user_id = r.id)) AS last_seen_at,
        (SELECT two_step FROM platform.staff_identity WHERE staff_user_id = r.id ORDER BY last_sign_in_at DESC LIMIT 1) AS two_step) s ON NOT r.support",
    // Whoever waits for a role is looked after by everyone who gives roles.
    mine: "NOT EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id)
      OR EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id AND clubs && {})",
    // A role at every club counts at this one.
    at: "EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id AND (clubs IS NULL OR clubs && {}))",
    many: None,
    search: "lower(r.name) LIKE {} OR lower(r.email) LIKE {} OR lower(r.number) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("number", Holds::Text).empty("r.number IS NULL").sort(&["coalesce(lower(r.number), '')"]),
        Field::new("role_id", Holds::Id).is("EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id AND role_id = ANY({}))"),
        Field::new("club_id", Holds::Id).is("EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id AND clubs && {})"),
        // Wherever in the region they hold a role, whether it was given for the region or for a club in it.
        Field::new("region_id", Holds::Region).is("EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id AND clubs && {})"),
        Field::new("every_club", Holds::Yes).is("EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = r.id AND clubs IS NULL)"),
        Field::new("can", Holds::OneOf(PERMISSIONS))
            .is("r.disabled_at IS NULL AND EXISTS (SELECT 1 FROM platform.staff_role h JOIN platform.role o ON o.id = h.role_id
            WHERE h.staff_user_id = r.id AND (o.everything OR o.permissions && {}) AND ({at}::uuid[] IS NULL OR h.clubs IS NULL OR h.clubs && {at}))"),
        Field::new("status", Holds::OneOf(&["active", "invited", "waiting", "off"])).is("s.state = ANY({})"),
        Field::new("two_step", Holds::Yes).is("s.two_step"),
        Field::new("signs_in", Holds::Word)
            .is("EXISTS (SELECT 1 FROM platform.staff_identity i LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id
            WHERE i.staff_user_id = r.id AND p.removed_at IS NULL AND coalesce(i.provider_id::text, 'password') = ANY({}))")
            .empty("NOT EXISTS (SELECT 1 FROM platform.staff_identity i LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id
            WHERE i.staff_user_id = r.id AND p.removed_at IS NULL)"),
        Field::new("waits_for_directory", Holds::Yes).is(concat!(
            "EXISTS (SELECT 1 FROM platform.staff_role h JOIN platform.role ro ON ro.id = h.role_id WHERE h.staff_user_id = r.id AND h.identity_id IS NULL AND ro.needs_directory) AND NOT ",
            in_directory!()
        )),
        Field::new("only_password", Holds::Yes).is(left_out!("r")),
        Field::new("invitable_to", Holds::Id).is(concat!(
            left_out!("r"),
            " AND EXISTS (SELECT 1 FROM platform.sign_in_provider p WHERE p.id = ANY({}) AND p.on_at IS NOT NULL
                AND split_part(lower(r.email), '@', 2) = ANY(p.domains))"
        )),
        Field::new("last_seen", Holds::Moment).is("s.last_seen_at").empty("s.last_seen_at IS NULL").sort(&["coalesce(s.last_seen_at, '-infinity')"]),
    ],
    usual: "name",
    sums: &[],
};

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ClubName {
    pub id: Uuid,
    pub name: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RoleHeld {
    pub id: Uuid,
    pub name: String,
    /// Whether it comes from a directory group.
    pub by_group: bool,
    /// Whether it waits, because it needs the company directory and they have not signed in with it.
    pub waits: bool,
    /// The region it is over, when it was given for one.
    #[serde(default)]
    pub region: Option<String>,
    /// The first three clubs it counts at, by name.
    pub clubs: Vec<ClubName>,
    /// At how many clubs it counts. Null for every club.
    pub club_count: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct StaffRow {
    pub id: Uuid,
    pub name: String,
    pub email: String,
    pub number: Option<String>,
    /// `active`, `invited` until the first sign in, `waiting` for a role, or `off`.
    pub status: String,
    #[schema(value_type = Vec<RoleHeld>)]
    pub roles: Stored<Vec<RoleHeld>>,
    /// When they last used Harbor.
    pub last_seen_at: Option<DateTime<Utc>>,
    /// The ways they have signed in, the first one first.
    #[schema(value_type = Vec<StaffWay>)]
    pub ways: Stored<Vec<StaffWay>>,
    /// Whether their last sign in showed a second step. Null when their directory did not say.
    pub two_step: Option<bool>,
    /// What went wrong with their password account.
    pub problem: Option<String>,
    pub version: i32,
}

#[derive(Serialize, ToSchema)]
pub struct StaffPage {
    pub rows: Vec<StaffRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// These rows of the staff list, in this order.
pub(crate) async fn rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<StaffRow>> {
    let sql = format!(
        "SELECT r.id, r.name, r.email, r.number, s.state AS status, s.last_seen_at, s.two_step, r.problem, r.version,
           coalesce((SELECT jsonb_agg(jsonb_build_object('id', ro.id, 'name', ro.name, 'by_group', h.by_group,
               'waits', ro.needs_directory AND NOT h.by_group AND NOT {}, 'region', g.name, 'club_count', cardinality(h.clubs),
               'clubs', coalesce((SELECT jsonb_agg(jsonb_build_object('id', c.id, 'name', c.name) ORDER BY c.name, c.id)
                 FROM (SELECT id, name FROM platform.club WHERE id = ANY(h.clubs) ORDER BY name, id LIMIT 3) c), '[]')) ORDER BY ro.everything DESC, ro.name, g.name NULLS FIRST)
             FROM (SELECT DISTINCT role_id, clubs, region_id, identity_id IS NOT NULL AS by_group FROM platform.staff_role WHERE staff_user_id = r.id) h
             JOIN platform.role ro ON ro.id = h.role_id LEFT JOIN platform.region g ON g.id = h.region_id), '[]') AS roles,
           coalesce((SELECT jsonb_agg(jsonb_build_object('provider_id', i.provider_id, 'name', coalesce(p.name, 'Email and password'), 'email', i.email) ORDER BY i.created_at, i.id)
             FROM platform.staff_identity i LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE i.staff_user_id = r.id AND p.removed_at IS NULL), '[]') AS ways
         FROM {} JOIN unnest($1::uuid[]) WITH ORDINALITY o (id, n) ON o.id = r.id ORDER BY o.n",
        in_directory!(),
        STAFF.from
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(ids).fetch_all(db).await?)
}

/// A page of the staff list.
#[utoipa::path(get, path = "/v1/staff/page", operation_id = "pageStaff", tag = "Administration", params(Ask),
    responses((status = 200, body = StaffPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<StaffPage>> {
    let mine = caller.clubs("staff.manage")?;
    let asked = STAFF.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    staff::settle(&app, Some(&ids)).await?;
    Ok(Json(StaffPage { rows: rows(&mut *app.pool.acquire().await?, &ids).await?, place }))
}

/// Places spread over the staff list, for moving through it quickly.
#[utoipa::path(get, path = "/v1/staff/marks", operation_id = "markStaff", tag = "Administration", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let mine = caller.clubs("staff.manage")?;
    let asked = STAFF.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

/// Find a member of staff to choose.
#[utoipa::path(get, path = "/v1/find/staff", operation_id = "findStaff", tag = "Administration", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    let mine = caller.clubs("staff.manage")?;
    let ids = q.ids()?;
    let at = lists::scope(&mut *app.pool.acquire().await?, q.scope.as_deref(), mine.as_deref()).await?;
    // Names that begin with what was typed come first.
    let rows: Vec<Choice> = sqlx::query_as(
        "WITH best AS (SELECT u.id, u.name, u.number, u.disabled_at, lower(u.name) LIKE ltrim($4[1], '%') AS begins FROM platform.staff_user u
           WHERE NOT u.support AND CASE WHEN $1::uuid[] IS NULL THEN u.disabled_at IS NULL ELSE u.id = ANY($1) END
             AND ($2::uuid[] IS NULL OR NOT EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = u.id)
               OR EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = u.id AND clubs && $2))
             AND ($3::uuid[] IS NULL OR EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = u.id AND (clubs IS NULL OR clubs && $3)))
             AND lower(u.name || ' ' || u.email || ' ' || coalesce(u.number, '')) LIKE ALL ($4::text[])
           ORDER BY begins DESC NULLS LAST, lower(u.name), u.id LIMIT $5)
         SELECT b.id, b.name, b.number, held.detail, CASE WHEN b.disabled_at IS NOT NULL THEN 'off' END AS state, NULL::text AS problem, NULL::text AS \"group\",
           true AS can, false AS asks_reason
         FROM best b LEFT JOIN LATERAL (
           SELECT ro.name || CASE WHEN g.id IS NOT NULL THEN ' over ' || g.name WHEN h.clubs IS NULL THEN ' at every club' WHEN cardinality(h.clubs) > 1 THEN ' at ' || cardinality(h.clubs) || ' clubs'
             ELSE ' at ' || coalesce((SELECT name FROM platform.club WHERE id = h.clubs[1]), 'no club') END AS detail
           FROM platform.staff_role h JOIN platform.role ro ON ro.id = h.role_id LEFT JOIN platform.region g ON g.id = h.region_id WHERE h.staff_user_id = b.id ORDER BY ro.everything DESC, ro.name LIMIT 1) held ON true
         ORDER BY b.begins DESC NULLS LAST, lower(b.name), b.id",
    )
    .bind(ids)
    .bind(mine)
    .bind(at)
    .bind(q.words())
    .bind(q.limit() + 1)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ChoiceList::new(rows, q.limit())))
}
