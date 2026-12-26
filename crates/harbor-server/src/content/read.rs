//! Lists of records, one record with everything around it, and what waits for a second person.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::content::{self, Change, Kind, Names, Values, Wrong};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::draft::cannot_answer;
use super::sentence::listed;
use super::{
    By, Kinds, STORED, Status, Stored, by_code, covers, drafts, ids_in, kind_of, kinds, names, open_clubs, overlaps, seen, sees, stored, title, today,
};
use crate::app::App;
use crate::auth::Caller;
use crate::catalog::{self, Shelf, Version};
use crate::change;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

/// Every kind of record, with its fields. Forms are made from this.
#[utoipa::path(get, path = "/v1/content/kinds", operation_id = "listContentKinds", tag = "Content", responses((status = 200, body = [Kind])))]
pub async fn list_kinds(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Kind>>> {
    caller.need_any(&["content.read", "content.write"])?;
    Ok(Json(kinds(&mut *app.pool.acquire().await?).await?))
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentAmountAt)]
pub struct AmountAt {
    pub amount_minor: i64,
    pub currency: String,
    /// None is every club.
    pub clubs: Vec<Uuid>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentRow)]
pub struct ItemRow {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    /// What tells it from the next one, in words.
    pub summary: Vec<String>,
    /// What a rule says in each of its fields, in words, by the name of the field. Empty for anything that is no rule.
    pub says: std::collections::BTreeMap<String, String>,
    /// None is every club.
    pub clubs: Vec<Uuid>,
    pub image: Option<Uuid>,
    /// Whether members can see it, or it counts, today.
    pub live: bool,
    /// Whether it was published while nothing followed it, and nobody has published it again.
    pub not_applied: bool,
    /// The day the next published version starts.
    pub next_on: Option<NaiveDate>,
    /// How far its draft is, when there is one.
    pub draft: Option<Status>,
    /// The standing prices of something that is sold.
    pub prices: Vec<AmountAt>,
    /// How often it is paid, for a plan and for the price of one: `monthly`, `yearly` or `once`.
    pub cadence: Option<String>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentPage)]
pub struct ItemPage {
    pub items: Vec<ItemRow>,
    /// Send this back as `after` for more.
    pub next: Option<Uuid>,
    /// How many of each kind there are for you to see, by its code.
    pub counts: std::collections::BTreeMap<String, i64>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FindItems {
    pub kind: Option<String>,
    /// Part of the name.
    pub search: Option<String>,
    pub club_id: Option<Uuid>,
    /// `live`, `draft`, `asked`, `approved`, `next` for what starts later, or `gone`.
    pub state: Option<String>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    kind: String,
    #[sqlx(json)]
    body: Values,
    live: bool,
    not_applied: bool,
    next_on: Option<NaiveDate>,
    updated_at: DateTime<Utc>,
    updated_by: Option<String>,
}

/// Records, by name.
#[utoipa::path(get, path = "/v1/content", operation_id = "listContent", tag = "Content", params(FindItems), responses((status = 200, body = ItemPage)))]
pub async fn list_items(State(app): State<App>, caller: Caller, Query(q): Query<FindItems>) -> Result<Json<ItemPage>> {
    let allowed = drafts(&caller)?;
    let mut db = app.pool.acquire().await?;
    let on = today(&mut db, &[]).await?;
    let kinds = by_code(&mut db).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.id, i.kind, CASE WHEN l.id IS NOT NULL AND NOT l.retires THEN l.body ELSE coalesce(d.body, n.body, g.body) END AS body, l.id IS NOT NULL AND NOT l.retires AS live, x.version_id IS NOT NULL AS not_applied, n.starts_on AS next_on,
           greatest(d.updated_at, g.published_at) AS updated_at, CASE WHEN d.item_id IS NOT NULL THEN d.writers -> -1 ->> 'name' ELSE g.published_by ->> 'name' END AS updated_by
         FROM catalog.item i LEFT JOIN catalog.draft d ON d.item_id = i.id
         LEFT JOIN LATERAL (SELECT * FROM catalog.standing_version v WHERE v.item_id = i.id AND (v.starts_on IS NULL OR v.starts_on <= $1)
             AND v.id NOT IN (SELECT version_id FROM catalog.not_applied) ORDER BY v.starts_on DESC NULLS LAST, v.number DESC LIMIT 1) l ON true
         LEFT JOIN LATERAL (SELECT * FROM catalog.standing_version v WHERE v.item_id = i.id AND v.starts_on > $1 AND v.id NOT IN (SELECT version_id FROM catalog.not_applied) ORDER BY v.starts_on, v.number DESC LIMIT 1) n ON true
         LEFT JOIN LATERAL (SELECT * FROM catalog.version v WHERE v.item_id = i.id ORDER BY v.number DESC LIMIT 1) g ON true
         LEFT JOIN catalog.not_applied x ON x.version_id = g.id
         WHERE d.item_id IS NOT NULL OR g.id IS NOT NULL",
    )
    .bind(on)
    .fetch_all(&mut *db)
    .await?;
    // A club has hundreds of these and not millions, so the rest is worked out here, where the
    // name of a price can be the name its plan has now.
    let waiting: std::collections::HashMap<Uuid, Status> =
        sqlx::query_as::<_, Stored>(STORED).fetch_all(&mut *db).await?.into_iter().map(|d| (d.item_id, d.status())).collect();
    let prices = catalog::in_effect(&mut db, &["price"], None, on).await?;
    let known = names(&mut db, &rows.iter().flat_map(|r| ids_in(&r.body)).collect::<Vec<_>>()).await?;
    let paid = |r: &Row| r.body.get("billing_cadence").and_then(Value::as_str).map(str::to_string);
    let cadences: std::collections::HashMap<Uuid, String> = rows.iter().filter_map(|r| Some((r.id, paid(r)?))).collect();
    let search = q.search.as_deref().unwrap_or_default().trim().to_lowercase();
    let mut counts = std::collections::BTreeMap::new();
    let mut items = Vec::new();
    for r in rows {
        let clubs = content::clubs(&r.body);
        if !overlaps(&allowed, &clubs) || q.club_id.is_some_and(|c| !clubs.is_empty() && !clubs.contains(&c)) {
            continue;
        }
        // What is only kept to read is shown when it is asked for.
        let Some(kind) = kinds.get(&r.kind).filter(|k| !k.ended || q.kind.as_ref() == Some(&k.code)) else { continue };
        let draft = waiting.get(&r.id).copied();
        let gone = !r.live && !r.not_applied && r.next_on.is_none() && draft.is_none();
        if !gone {
            *counts.entry(r.kind.clone()).or_insert(0) += 1;
        }
        let wanted = match q.state.as_deref().unwrap_or_default() {
            "" => !gone,
            "live" => r.live,
            "draft" => draft.is_some(),
            "asked" => draft == Some(Status::Asked),
            "approved" => draft == Some(Status::Approved),
            "next" => r.next_on.is_some(),
            "gone" => gone,
            _ => return Err(Error::invalid("state", "Use live, draft, asked, approved, next or gone.")),
        };
        let title = title(kind, &r.body, &known);
        if !wanted || q.kind.as_ref().is_some_and(|k| *k != r.kind) || !title.to_lowercase().contains(&search) {
            continue;
        }
        let price =
            |p: &Version| p.money("amount").map(|(amount_minor, currency)| AmountAt { amount_minor, currency: currency.into(), clubs: p.clubs.clone() });
        items.push(ItemRow {
            id: r.id,
            title,
            summary: summary(kind, &r.body, &known),
            says: if kind.section == "rules" { says(kind, &r.body, &known) } else { Default::default() },
            image: r.body.get("image").and_then(Value::as_str).and_then(|i| i.parse().ok()),
            live: r.live,
            not_applied: r.not_applied,
            next_on: r.next_on,
            draft,
            prices: if kind.sold {
                prices.iter().filter(|p| p.runs(on) && overlaps(&allowed, &p.clubs) && p.ids("product").contains(&r.id)).filter_map(price).collect()
            } else {
                Vec::new()
            },
            cadence: if r.kind == "price" {
                r.body.get("product").and_then(Value::as_str).and_then(|p| cadences.get(&p.parse().ok()?).cloned())
            } else {
                cadences.get(&r.id).cloned()
            },
            updated_at: r.updated_at,
            updated_by: r.updated_by,
            clubs,
            kind: r.kind,
        });
    }
    items.sort_by_key(|i| (i.title.to_lowercase(), i.id));
    if let Some(after) = q.after {
        let at = items.iter().position(|i| i.id == after).ok_or_else(|| Error::invalid("after", "Start from the first page again."))?;
        items.drain(..=at);
    }
    let limit = q.limit.unwrap_or(100).clamp(1, 500) as usize;
    let more = items.len() > limit;
    items.truncate(limit);
    Ok(Json(ItemPage { next: items.last().filter(|_| more).map(|i| i.id), items, counts }))
}

pub(super) fn says(kind: &Kind, values: &Values, names: &Names) -> std::collections::BTreeMap<String, String> {
    let words = |f: &content::Field| match content::ids(values, &f.name)[..] {
        [] | [_] => content::say(f, values.get(&f.name), names),
        ref many => Some(listed(&many.iter().filter_map(|id| names.get(id).cloned()).collect::<Vec<_>>(), &f.label.to_lowercase())),
    };
    kind.fields.iter().filter(|f| content::shown(f, values)).filter_map(|f| Some((f.name.clone(), words(f)?))).collect()
}

pub(super) fn summary(kind: &Kind, values: &Values, names: &Names) -> Vec<String> {
    let fields = kind.summary_from.iter().filter_map(|n| kind.field(n)).filter(|f| content::shown(f, values));
    fields.filter_map(|f| content::say(f, values.get(&f.name), names)).filter(|s| !s.is_empty()).collect()
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentGiven)]
pub struct Given {
    pub approved: bool,
    pub note: Option<String>,
    pub by: By,
    pub at: DateTime<Utc>,
    /// Whether it was given for the draft as it is now.
    pub current: bool,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentAsked)]
pub struct Asked {
    pub by: By,
    pub at: DateTime<Utc>,
    pub note: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentInRelease)]
pub struct InRelease {
    pub id: Uuid,
    pub name: String,
    pub starts_on: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentDraft)]
pub struct DraftView {
    pub version: i32,
    #[schema(value_type = Object)]
    pub values: Values,
    /// Publishing it takes the record away.
    pub retires: bool,
    pub status: Status,
    /// What has to be put right before it can go out.
    pub problems: Vec<Wrong>,
    /// What differs from the newest version.
    pub changes: Vec<Change>,
    /// Everyone who wrote part of it, the last one last.
    pub writers: Vec<By>,
    pub asked: Option<Asked>,
    pub answer: Option<Given>,
    pub release: Option<InRelease>,
    pub restored_from: Option<i32>,
    /// Whether an import changed the record after this was begun. Saving it again says you have seen that.
    pub outdated: bool,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ContentWhen)]
pub enum When {
    InEffect,
    /// Published, and its day has not come.
    Later,
    Before,
    CalledOff,
    /// Published while nothing followed it. It counts once somebody publishes it again.
    NotApplied,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentVersion)]
pub struct VersionView {
    pub version_id: Uuid,
    pub number: i32,
    pub title: String,
    #[schema(value_type = Object)]
    pub values: Values,
    pub retires: bool,
    pub when: When,
    /// Missing when it has been so since before Harbor.
    pub starts_on: Option<NaiveDate>,
    /// `harbor` or `import`.
    pub origin: String,
    pub restored_from: Option<i32>,
    pub written_by: Vec<By>,
    pub approved_by: Option<By>,
    pub published_by: By,
    pub published_at: DateTime<Utc>,
    pub release: Option<String>,
    /// What differs from the version before it.
    pub changes: Vec<Change>,
}

/// Something that points at this record.
#[derive(Serialize, ToSchema)]
#[schema(as = ContentRelated)]
pub struct Related {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub summary: Vec<String>,
    /// The field that points here.
    pub field: String,
    pub live: bool,
    /// What is on its way to it.
    pub next: Option<Next>,
}

/// What something will be, from when, and who has to agree.
#[derive(Serialize, ToSchema)]
#[schema(as = ContentNext)]
pub struct Next {
    /// The same parts as the summary of what it is now.
    pub summary: Vec<String>,
    /// It goes away instead.
    pub retires: bool,
    /// How far its draft is. Missing when it is published and only waits for its day.
    pub status: Option<Status>,
    /// Missing when it starts as soon as somebody publishes it.
    pub starts_on: Option<NaiveDate>,
    /// The name of the release it goes out with.
    pub release: Option<String>,
    /// Who can approve it. Missing when nobody has to, and for a key.
    pub approvers: Option<Vec<By>>,
}

/// A published version whose day has not come.
#[derive(FromRow)]
struct Later {
    item_id: Uuid,
    kind: String,
    #[sqlx(json)]
    body: Values,
    starts_on: NaiveDate,
    retires: bool,
}

/// Somebody whose role lets them approve, and where. None is every club.
type Approver = (Uuid, String, Option<Vec<Uuid>>);

async fn approvers(db: &mut PgConnection) -> Result<Vec<Approver>> {
    Ok(sqlx::query_as(
        "WITH held AS (
           SELECT staff_user_id, role_id, clubs FROM platform.role_grant
           UNION ALL
           SELECT i.staff_user_id, g.role_id, g.clubs FROM platform.staff_identity i JOIN platform.sign_in_provider p ON p.id = i.provider_id AND p.on_at IS NOT NULL
           JOIN platform.group_rule g ON g.provider_id = p.id AND g.group_value = ANY(i.groups))
         SELECT u.id, u.name, h.clubs FROM held h JOIN platform.role r ON r.id = h.role_id JOIN platform.staff_user u ON u.id = h.staff_user_id
         WHERE u.disabled_at IS NULL AND (NOT r.needs_directory OR EXISTS (SELECT 1 FROM platform.staff_identity i
           JOIN platform.sign_in_provider p ON p.id = i.provider_id AND p.on_at IS NOT NULL WHERE i.staff_user_id = u.id))
           AND (r.everything OR 'content.publish' = ANY(r.permissions)) ORDER BY lower(u.name), u.id",
    )
    .fetch_all(db)
    .await?)
}

/// Those who wrote no part of a draft and cover every place it is for, or was for.
fn who_can_approve(all: &[Approver], draft: &Stored, places: &[Vec<Uuid>]) -> Vec<By> {
    let mut found: Vec<By> = Vec::new();
    for (id, name, _) in all {
        if draft.wrote(*id) || found.iter().any(|b| b.id == Some(*id)) {
            continue;
        }
        let everywhere = all.iter().any(|a| a.0 == *id && a.2.is_none());
        let at = |club: &Uuid| all.iter().any(|a| a.0 == *id && a.2.as_ref().is_some_and(|c| c.contains(club)));
        if everywhere || places.iter().all(|p| !p.is_empty() && p.iter().all(at)) {
            found.push(By { id: Some(*id), kind: "staff".into(), name: name.clone() });
        }
    }
    found
}

/// What something that is sold cannot do without.
#[derive(Serialize, ToSchema)]
#[schema(as = ContentMissing)]
pub struct Missing {
    /// `price`.
    pub kind: String,
    pub club_id: Uuid,
    pub club: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentMay)]
pub struct May {
    pub write: bool,
    pub publish: bool,
    /// Why you cannot approve this draft. Missing when you can.
    pub not_approve: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Content)]
pub struct ItemAnswer {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub draft: Option<DraftView>,
    pub live: Option<VersionView>,
    /// Published versions whose day has not come.
    pub later: Vec<VersionView>,
    /// The newest version, when it was published while nothing followed it.
    pub not_applied: Option<VersionView>,
    pub related: Vec<Related>,
    pub missing: Vec<Missing>,
    /// Memberships on it today, for a plan.
    pub held_by: i64,
    pub may: May,
}

/// Every version of a record, newest first.
pub(super) async fn versions(db: &mut PgConnection, kinds: &Kinds, id: Uuid) -> Result<Vec<VersionView>> {
    #[derive(FromRow)]
    struct Raw {
        id: Uuid,
        kind: String,
        number: i32,
        title: String,
        #[sqlx(json)]
        body: Values,
        retires: bool,
        starts_on: Option<NaiveDate>,
        origin: String,
        restored_from: Option<i32>,
        written_by: Value,
        approved_by: Option<Value>,
        published_by: Value,
        published_at: DateTime<Utc>,
        release: Option<String>,
        called_off: bool,
        not_applied: bool,
    }
    let rows: Vec<Raw> = sqlx::query_as(
        "SELECT v.id, i.kind, v.number, v.title, v.body, v.retires, v.starts_on, v.origin, v.restored_from, v.written_by, a.by AS approved_by, v.published_by, v.published_at,
           r.name AS release, EXISTS (SELECT 1 FROM catalog.called_off WHERE version_id = v.id) AS called_off,
           EXISTS (SELECT 1 FROM catalog.not_applied WHERE version_id = v.id) AS not_applied
         FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id LEFT JOIN catalog.approval a ON a.id = v.approval_id LEFT JOIN catalog.release r ON r.id = v.release_id
         WHERE v.item_id = $1 ORDER BY v.number DESC",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let Some(kind) = rows.first().map(|r| kind_of(kinds, &r.kind)).transpose()? else { return Ok(Vec::new()) };
    let on = today(db, &[]).await?;
    let known = names(db, &rows.iter().flat_map(|r| ids_in(&r.body)).collect::<Vec<_>>()).await?;
    let started = |r: &&Raw| !r.called_off && !r.not_applied && r.starts_on.is_none_or(|d| d <= on);
    let now = rows.iter().filter(started).max_by_key(|r| (r.starts_on, r.number)).map(|r| r.number);
    let mut out = Vec::with_capacity(rows.len());
    for (n, r) in rows.iter().enumerate() {
        let before = rows[n + 1..].iter().find(|b| !b.called_off).map(|b| &b.body);
        out.push(VersionView {
            version_id: r.id,
            number: r.number,
            title: r.title.clone(),
            values: r.body.clone(),
            retires: r.retires,
            when: match r {
                r if r.called_off => When::CalledOff,
                r if r.not_applied => When::NotApplied,
                r if Some(r.number) == now => When::InEffect,
                r if r.starts_on.is_some_and(|d| d > on) => When::Later,
                _ => When::Before,
            },
            starts_on: r.starts_on,
            origin: r.origin.clone(),
            restored_from: r.restored_from,
            written_by: serde_json::from_value(r.written_by.clone())?,
            approved_by: r.approved_by.clone().map(serde_json::from_value).transpose()?,
            published_by: super::who(&r.published_by),
            published_at: r.published_at,
            release: r.release.clone(),
            changes: content::changes(kind, before, &r.body, &known),
        });
    }
    Ok(out)
}

pub(super) async fn draft_view(db: &mut PgConnection, kind: &Kind, d: &Stored) -> Result<DraftView> {
    let before: Option<Value> = sqlx::query_scalar("SELECT body FROM catalog.standing_version WHERE item_id = $1 ORDER BY number DESC LIMIT 1")
        .bind(d.item_id)
        .fetch_optional(&mut *db)
        .await?;
    let before = before.as_ref().and_then(Value::as_object);
    let known = names(db, &before.map(ids_in).into_iter().flatten().chain(ids_in(&d.body)).collect::<Vec<_>>()).await?;
    let release: Option<(Uuid, String, Option<NaiveDate>)> =
        sqlx::query_as("SELECT id, name, starts_on FROM catalog.release WHERE id = $1").bind(d.release_id).fetch_optional(&mut *db).await?;
    let text = |v: &Value, k: &str| v[k].as_str().map(String::from);
    let at = |v: &Value| v["at"].as_str().and_then(|t| t.parse().ok()).unwrap_or(d.updated_at);
    let status = d.status();
    Ok(DraftView {
        version: d.version,
        values: d.body.clone(),
        retires: d.retires,
        status,
        problems: if d.retires { Vec::new() } else { content::problems(kind, &d.body) },
        changes: content::changes(kind, before, &d.body, &known),
        writers: d.writers.clone(),
        asked: d.asked.as_ref().filter(|_| status == Status::Asked).map(|a| Asked { by: super::who(&a["by"]), at: at(a), note: text(a, "note") }),
        answer: d.answered.as_ref().map(|a| Given {
            approved: a["approved"] == json!(true),
            note: text(a, "note"),
            by: super::who(&a["by"]),
            at: at(a),
            current: a["draft_version"] == json!(d.version),
        }),
        release: release.map(|(id, name, starts_on)| InRelease { id, name, starts_on }),
        restored_from: d.restored_from,
        outdated: d.outdated(),
        updated_at: d.updated_at,
    })
}

/// One record as the caller may see it.
pub(super) async fn item(db: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<ItemAnswer> {
    let allowed = sees(caller);
    let places = seen(db, caller, id).await?;
    let code: Option<String> = sqlx::query_scalar("SELECT kind FROM catalog.item WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    let code = code.ok_or_else(|| Error::not_found("record"))?;
    let kinds = by_code(db).await?;
    let kind = kind_of(&kinds, &code)?;
    let draft = stored(db, id, false).await?;
    let mut all = versions(db, &kinds, id).await?;
    let newest = all.iter().find(|v| v.when != When::CalledOff).or(all.first()).map(|v| v.values.clone());
    let values = draft.as_ref().map(|d| d.body.clone()).or(newest).ok_or_else(|| Error::not_found("record"))?;
    let clubs = content::clubs(&values);
    let may = May {
        write: !kind.ended && places.iter().all(|at| covers(caller, "content.write", at).is_ok()),
        publish: !kind.ended && places.iter().all(|at| covers(caller, "content.publish", at).is_ok()),
        not_approve: if kind.ended { Some("This is kept to read.".into()) } else { draft.as_ref().and_then(|d| cannot_answer(caller, d)) },
    };
    let known = names(db, &ids_in(&values)).await?;
    let (related, missing) = around(db, caller, &kinds, kind, id, &clubs, &allowed).await?;
    let held_by = sqlx::query_scalar("SELECT count(*) FROM memberships.membership WHERE plan_id = $1 AND state IN ('active', 'frozen', 'pending') AND ($2::uuid[] IS NULL OR club_id = ANY($2))")
        .bind(id)
        .bind(&allowed)
        .fetch_one(&mut *db)
        .await?;
    let mut later: Vec<VersionView> = Vec::new();
    while let Some(n) = all.iter().position(|v| v.when == When::Later) {
        later.push(all.remove(n));
    }
    later.sort_by_key(|v| (v.starts_on, v.number));
    let not_applied =
        all.iter().position(|v| v.when != When::CalledOff).filter(|n| later.is_empty() && all[*n].when == When::NotApplied).map(|n| all.remove(n));
    Ok(ItemAnswer {
        id,
        title: title(kind, &values, &known),
        draft: match &draft {
            Some(d) => Some(draft_view(db, kind, d).await?),
            None => None,
        },
        live: all.into_iter().find(|v| v.when == When::InEffect && !v.retires),
        later,
        not_applied,
        related,
        missing,
        held_by,
        may,
        kind: code,
    })
}

/// What points at a record, and what it still needs before it can be sold.
async fn around(
    db: &mut PgConnection,
    caller: &Caller,
    kinds: &Kinds,
    kind: &Kind,
    id: Uuid,
    clubs: &[Uuid],
    allowed: &Option<Vec<Uuid>>,
) -> Result<(Vec<Related>, Vec<Missing>)> {
    let on = today(db, clubs).await?;
    let live = catalog::in_effect(db, &[], None, on).await?;
    let drafts: Vec<Stored> = sqlx::query_as(STORED).fetch_all(&mut *db).await?;
    let later: Vec<Later> = sqlx::query_as(
        "SELECT DISTINCT ON (item_id) item_id, kind, body, starts_on, retires FROM catalog.standing_version WHERE starts_on > $1 AND id NOT IN (SELECT version_id FROM catalog.not_applied) ORDER BY item_id, starts_on, number DESC",
    )
    .bind(on)
    .fetch_all(&mut *db)
    .await?;
    let mut related: Vec<Related> = Vec::new();
    let written = live.iter().map(|v| &v.values).chain(later.iter().map(|v| &v.body)).chain(drafts.iter().map(|d| &d.body));
    let known = names(db, &written.flat_map(ids_in).collect::<Vec<_>>()).await?;
    let mut look = |item: Uuid, code: &str, values: &Values, is_live: bool| {
        let Some(k) = kinds.get(code).filter(|k| !k.ended && overlaps(allowed, &content::clubs(values))) else { return };
        let Some((field, ..)) = content::links(k, values).into_iter().find(|(_, _, to)| *to == id) else { return };
        if related.iter().any(|r| r.id == item) {
            return;
        }
        related.push(Related {
            id: item,
            kind: code.into(),
            title: title(k, values, &known),
            summary: summary(k, values, &known),
            field,
            live: is_live,
            next: None,
        });
    };
    live.iter().for_each(|v| look(v.item_id, &v.kind, &v.values, true));
    later.iter().for_each(|v| look(v.item_id, &v.kind, &v.body, false));
    drafts.iter().for_each(|d| look(d.item_id, &d.kind, &d.body, false));
    let releases: Vec<(Uuid, String, Option<NaiveDate>)> = sqlx::query_as("SELECT id, name, starts_on FROM catalog.release WHERE id = ANY($1)")
        .bind(drafts.iter().filter_map(|d| d.release_id).collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
    let people = if matches!(caller, Caller::Staff { .. }) { Some(approvers(db).await?) } else { None };
    for r in &mut related {
        let Some(k) = kinds.get(&r.kind) else { continue };
        let version = later.iter().find(|v| v.item_id == r.id);
        if let Some(d) = drafts.iter().find(|d| d.item_id == r.id).filter(|d| overlaps(allowed, &d.clubs())) {
            let release = releases.iter().find(|x| Some(x.0) == d.release_id);
            let status = d.status();
            let mut places = vec![d.clubs()];
            places.extend(live.iter().filter(|v| v.item_id == r.id).map(|v| v.clubs.clone()));
            places.extend(version.map(|v| content::clubs(&v.body)));
            r.next = Some(Next {
                summary: summary(k, &d.body, &known),
                retires: d.retires,
                status: Some(status),
                starts_on: release.and_then(|x| x.2).filter(|day| *day > on),
                release: release.map(|x| x.1.clone()),
                approvers: people.as_ref().filter(|_| k.needs_review && status != Status::Approved).map(|all| who_can_approve(all, d, &places)),
            });
        } else if let Some(v) = version.filter(|v| overlaps(allowed, &content::clubs(&v.body))) {
            let summary = summary(k, &v.body, &known);
            r.next = Some(Next { summary, retires: v.retires, status: None, starts_on: Some(v.starts_on), release: None, approvers: None });
        }
    }
    related.sort_by(|a, b| (&a.kind, &a.title, a.id).cmp(&(&b.kind, &b.title, b.id)));
    let mut missing = Vec::new();
    if kind.sold {
        // As if everything being written were published, so a price that is on its way is not asked for again.
        let mut world = live;
        for d in drafts.iter().filter(|d| !d.retires) {
            world.retain(|v| v.item_id != d.item_id);
            world.push(as_version(d, on));
        }
        for club in open_clubs(db).await?.into_iter().filter(|c| (clubs.is_empty() || clubs.contains(&c.id)) && overlaps(allowed, &[c.id])) {
            let shelf = Shelf::from(&world, club.id, on);
            if shelf.standing_price(id).is_none() {
                missing.push(Missing { kind: "price".into(), club_id: club.id, club: club.name.clone() });
            }
        }
    }
    Ok((related, missing))
}

/// A draft as if it were published. It has no version yet, so it goes by the id of its record.
pub(super) fn as_version(d: &Stored, on: NaiveDate) -> Version {
    Version {
        version_id: d.item_id,
        item_id: d.item_id,
        kind: d.kind.clone(),
        number: d.newest.unwrap_or(0) + 1,
        title: d.title.clone(),
        clubs: d.clubs(),
        starts_on: Some(on),
        values: d.body.clone(),
    }
}

/// One record: its draft, what members see now, what comes later, and what points at it.
#[utoipa::path(get, path = "/v1/content/{id}", operation_id = "readContent", tag = "Content", params(("id" = Uuid, Path)),
    responses((status = 200, body = ItemAnswer), (status = 404, body = Problem)))]
pub async fn read_item(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    drafts(&caller)?;
    let found = item(&mut *app.pool.acquire().await?, &caller, id).await?;
    let version = found.draft.as_ref().map(|d| d.version);
    let mut reply = Json(found).into_response();
    if let Some(v) = version {
        reply.headers_mut().insert(header::ETAG, change::etag(v)?);
    }
    Ok(reply)
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentWaiting)]
pub struct Waiting {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub summary: Vec<String>,
    pub draft: DraftView,
    pub not_approve: Option<String>,
}

/// Drafts that wait for a second person, the longest wait first.
#[utoipa::path(get, path = "/v1/content/reviews", operation_id = "listContentReviews", tag = "Content", responses((status = 200, body = [Waiting])))]
pub async fn reviews(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Waiting>>> {
    let allowed = drafts(&caller)?;
    let mut db = app.pool.acquire().await?;
    let kinds = by_code(&mut db).await?;
    let sql = format!("{STORED} WHERE d.asked IS NOT NULL ORDER BY d.asked ->> 'at', d.item_id");
    let mut out = Vec::new();
    for d in sqlx::query_as::<_, Stored>(fixed(sql)).fetch_all(&mut *db).await? {
        if d.status() != Status::Asked || !overlaps(&allowed, &d.clubs()) {
            continue;
        }
        let kind = kind_of(&kinds, &d.kind)?;
        if kind.ended {
            continue;
        }
        let known = names(&mut db, &ids_in(&d.body)).await?;
        out.push(Waiting {
            id: d.item_id,
            kind: d.kind.clone(),
            title: title(kind, &d.body, &known),
            summary: summary(kind, &d.body, &known),
            draft: draft_view(&mut db, kind, &d).await?,
            not_approve: cannot_answer(&caller, &d),
        });
    }
    Ok(Json(out))
}
