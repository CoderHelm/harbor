//! What a member would see and pay, before anything is published.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDate;
use harbor_core::content::{self, Kind, Values};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::read::as_version;
use super::{Kinds, STORED, Stored, by_code, drafts, ids_in, kind_of, names, overlaps, seen, sentence, stored, title};
use crate::app::App;
use crate::auth::Caller;
use crate::catalog::{self, Price, Shelf, Version, Who};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::people;

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentAskPreview)]
pub struct AskPreview {
    pub club_id: Uuid,
    /// Somebody to look through the eyes of. Missing is somebody nothing is known about, or for an offer somebody who gets it.
    pub person_id: Option<Uuid>,
    /// The day to look at. Missing is today at the club.
    pub on: Option<NaiveDate>,
    /// The code of an offer they give.
    pub code: Option<String>,
    /// What is typed and not saved yet, by field name. Null clears one.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: Values,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentFact)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentPart)]
pub struct Part {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub facts: Vec<Fact>,
}

/// What it does to something that is sold.
#[derive(Serialize, ToSchema)]
#[schema(as = ContentSold)]
pub struct Sold {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    #[schema(value_type = Object)]
    pub values: Values,
    /// What they pay as things stand. Missing when it cannot be bought there.
    pub now: Option<Price>,
    /// What they would pay with this published.
    pub then: Option<Price>,
    /// What it lets them do, with this published.
    pub allows: Vec<Part>,
    /// The rules that would go with it.
    pub rules: Vec<Part>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentPreview)]
pub struct Preview {
    pub on: NaiveDate,
    /// Whether the record is for this club at all.
    pub here: bool,
    pub kind: String,
    pub title: String,
    #[schema(value_type = Object)]
    pub values: Values,
    pub facts: Vec<Fact>,
    /// The whole rule in a few sentences. Given for a rule about freezes, leaving, changing plan or exceptions.
    pub says: Option<String>,
    pub sold: Option<Sold>,
    /// What the words in braces turn into for this person.
    pub fill: BTreeMap<String, String>,
    /// What each id in the values is called.
    #[schema(value_type = Object)]
    pub names: BTreeMap<Uuid, String>,
}

/// Puts what somebody typed and has not saved over what is there. A field that was emptied goes.
fn typed(kind: &Kind, sent: &Values, over: &mut Values) -> Result<()> {
    let shaped = content::shape(kind, sent).map_err(|w| Error::invalid(&w.field, w.message))?;
    for name in sent.keys() {
        over.remove(name);
    }
    over.extend(shaped);
    Ok(())
}

/// What a member would see and pay with this draft published, at one club, for one person, on one day.
/// Drafts in the same release count too. Changes nothing.
#[utoipa::path(post, path = "/v1/content/{id}/preview", operation_id = "previewContent", tag = "Content", params(("id" = Uuid, Path)), request_body = AskPreview,
    responses((status = 200, body = Preview), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, ask: Sent<AskPreview>) -> Result<Json<Preview>> {
    let allowed = drafts(&caller)?;
    let Json(mut ask) = ask?;
    if !overlaps(&allowed, &[ask.club_id]) {
        return Err(Error::forbidden("Your role does not cover this club."));
    }
    let mut db = app.pool.acquire().await?;
    seen(&mut db, &caller, id).await?;
    if let Some(person) = ask.person_id {
        ask.person_id = Some(people::known_at(&mut db, person, &caller.clubs("people.read")?).await?);
    }
    let kinds = by_code(&mut db).await?;
    let on = match ask.on {
        Some(d) => d,
        None => catalog::today(&mut db, ask.club_id).await?,
    };
    let before = Shelf::load(&mut db, ask.club_id, on).await?;
    let mut after = Shelf::load(&mut db, ask.club_id, on).await?;
    let (this, retires) = match stored(&mut db, id, false).await? {
        Some(mut d) => {
            let kind = kind_of(&kinds, &d.kind)?;
            typed(kind, &ask.values, &mut d.body)?;
            d.title = title(kind, &d.body, &names(&mut db, &ids_in(&d.body)).await?);
            if d.release_id.is_some() {
                let sql = format!("{STORED} WHERE d.release_id = $1 AND d.item_id <> $2");
                for mate in sqlx::query_as::<_, Stored>(fixed(sql)).bind(d.release_id).bind(id).fetch_all(&mut *db).await? {
                    after.put(as_version(&mate, on), mate.retires);
                }
            }
            (as_version(&d, on), d.retires)
        }
        None => {
            let mut live = catalog::in_effect(&mut db, &[], None, on).await?.into_iter().find(|v| v.item_id == id).ok_or_else(|| Error::not_found("record"))?;
            typed(kind_of(&kinds, &live.kind)?, &ask.values, &mut live.values)?;
            live.clubs = content::clubs(&live.values);
            (live, false)
        }
    };
    let mut shown = this.clone();
    if this.kind == "offer" && ask.person_id.is_none() {
        // With nobody chosen it is shown to somebody who gets it, or there would be nothing to see.
        shown.values.retain(|field, _| !catalog::ASKS.contains(&field.as_str()));
    }
    after.put(shown, retires);
    let kind = kind_of(&kinds, &this.kind)?;
    let who = match ask.person_id {
        Some(p) => Some(Who::of(&mut db, p, on).await?),
        None => None,
    };
    let product = match kind.sold {
        true => Some(id),
        false => about(&mut db, &this, &after).await?,
    };
    let known = names(&mut db, &after_ids(&this, &after, product)).await?;
    let facts = |v: &Version| facts(&kinds, v, &known);
    let part = |v: &Version| Part { id: v.item_id, kind: v.kind.clone(), title: v.title.clone(), facts: facts(v) };
    let sold = product.and_then(|p| after.item(p).or(before.item(p))).map(|p| Sold {
        id: p.item_id,
        kind: p.kind.clone(),
        title: p.title.clone(),
        values: p.values.clone(),
        now: before.item(p.item_id).and_then(|_| before.price(p.item_id, who.as_ref(), ask.code.as_deref())),
        then: after.item(p.item_id).and_then(|_| after.price(p.item_id, who.as_ref(), ask.code.as_deref())),
        allows: after.entitlements(p.item_id).into_iter().map(part).collect(),
        rules: after.rules(p.item_id).into_iter().map(part).collect(),
    });
    let fill = fill(&mut db, ask.person_id, ask.club_id, on, sold.as_ref()).await?;
    let mut called = names(&mut db, &ids_in(&this.values)).await?.into_iter().collect::<BTreeMap<_, _>>();
    if let Some(s) = &sold {
        called.insert(s.id, s.title.clone());
    }
    let says = says(&mut db, &this).await?;
    Ok(Json(Preview {
        on,
        says,
        here: !retires && (this.clubs.is_empty() || this.clubs.contains(&ask.club_id)),
        facts: facts(&this),
        kind: this.kind.clone(),
        title: this.title.clone(),
        values: this.values,
        sold,
        fill,
        names: called,
    }))
}

async fn says(db: &mut PgConnection, this: &Version) -> Result<Option<String>> {
    if !matches!(this.kind.as_str(), "freeze_policy" | "cancel_policy" | "plan_change" | "exception_rule") {
        return Ok(None);
    }
    let known = names(db, &ids_in(&this.values)).await?;
    let called = |ids: Vec<Uuid>| ids.iter().map(|id| known.get(id).cloned().unwrap_or_else(|| "something removed".into())).collect::<Vec<_>>();
    let (v, plans, clubs) = (&this.values, called(this.ids("products")), called(this.ids("clubs")));
    match this.kind.as_str() {
        "cancel_policy" => return Ok(Some(sentence::leaving(v, &plans, &clubs, &called(this.ids("free_for"))))),
        "plan_change" => return Ok(Some(sentence::changing(v, &plans, &called(this.ids("into")), &clubs))),
        "exception_rule" => return Ok(Some(sentence::exceptions(v, &clubs))),
        _ => {}
    }
    let kind = this.ids("freeze_kind").first().copied();
    let ordinary: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM memberships.freeze_kind WHERE item_id = $1 AND code = 'ordinary')").bind(kind).fetch_one(db).await?;
    let kind = kind.filter(|_| !ordinary).and_then(|k| known.get(&k));
    Ok(Some(sentence::freeze(v, kind.map(String::as_str), &plans, &clubs)))
}

fn after_ids(this: &Version, shelf: &Shelf, product: Option<Uuid>) -> Vec<Uuid> {
    let mut out = ids_in(&this.values);
    if let Some(p) = product {
        for v in shelf.entitlements(p).into_iter().chain(shelf.rules(p)) {
            out.extend(ids_in(&v.values));
        }
    }
    out
}

fn facts(kinds: &Kinds, v: &Version, known: &content::Names) -> Vec<Fact> {
    let Some(kind) = kinds.get(&v.kind) else { return Vec::new() };
    let shown = kind.fields.iter().filter(|f| !f.private && f.name != kind.title_from && v.values.contains_key(&f.name) && content::shown(f, &v.values));
    shown.filter_map(|f| Some(Fact { label: f.label.clone(), value: content::say(f, v.values.get(&f.name), known)? })).collect()
}

/// The product to show a price or a rule on: the first one it names, or the one most people hold there.
async fn about(db: &mut PgConnection, this: &Version, shelf: &Shelf) -> Result<Option<Uuid>> {
    if !matches!(this.kind.as_str(), "price" | "offer" | "entitlement" | "freeze_policy" | "cancel_policy") {
        return Ok(None);
    }
    let named = this.ids("product").into_iter().chain(this.ids("products")).find(|p| shelf.item(*p).is_some());
    if named.is_some() || this.values.contains_key("product") || this.values.contains_key("products") {
        return Ok(named);
    }
    let most: Vec<Uuid> = sqlx::query_scalar(
        "SELECT plan_id FROM memberships.membership WHERE club_id = $1 AND state IN ('active', 'frozen') GROUP BY plan_id ORDER BY count(*) DESC, plan_id",
    )
    .bind(shelf.club)
    .fetch_all(db)
    .await?;
    Ok(most.into_iter().find(|p| shelf.standing_price(*p).is_some()).or_else(|| shelf.all("plan").next().map(|p| p.item_id)))
}

async fn fill(db: &mut PgConnection, person: Option<Uuid>, club: Uuid, on: NaiveDate, sold: Option<&Sold>) -> Result<BTreeMap<String, String>> {
    let club: String = sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1")
        .bind(club)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| Error::not_found("club"))?;
    let mut out = BTreeMap::from([("club_name".to_string(), club), ("today".into(), on.to_string()), ("date".into(), on.to_string())]);
    if let Some(p) = person {
        let row: Option<(String, String, Option<NaiveDate>)> =
            sqlx::query_as("SELECT coalesce(preferred_name, first_name), first_name || ' ' || last_name, birth_date FROM people.person WHERE id = $1")
                .bind(p)
                .fetch_optional(db)
                .await?;
        if let Some((first, name, born)) = row {
            out.extend([("first_name".to_string(), first), ("member_name".into(), name.clone()), ("signer_name".into(), name)]);
            out.extend(born.map(|b| ("birth_date".to_string(), b.to_string())));
        }
    }
    if let Some(s) = sold {
        out.insert("plan_name".into(), s.title.clone());
        if let Some(p) = &s.then {
            let text = format!("{} {}", harbor_core::money::format(p.amount_minor, &p.currency), p.currency);
            out.extend([("price".to_string(), text.clone()), ("amount".into(), text)]);
        }
    }
    Ok(out)
}
