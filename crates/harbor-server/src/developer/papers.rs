//! Papers a member has to sign, the page where they sign them, and what was signed.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use chrono::{Duration, NaiveDate, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::classes;
use super::door::Member;
use super::me::acts_for;
use super::parts::{Asker, Page, Paper, PaperFor};
use crate::access::Club;
use crate::app::App;
use crate::change::{audit, event};
use crate::db::fixed;
use crate::documents::ForClass;
use crate::error::{Error, Problem, Result};
use crate::{auth, documents, signing};

/// Long enough to read and sign. A new one is one press away.
const MINUTES: i64 = 60;

/// The club whose papers count for each of them: their own, or the one their membership is at.
async fn clubs_of(db: &mut PgConnection, people: &[Uuid]) -> Result<Vec<(Uuid, Uuid)>> {
    Ok(sqlx::query_as(
        "SELECT id, club FROM (SELECT p.id, p.birth_date, coalesce(p.home_club_id, (SELECT m.club_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
           WHERE mp.person_id = p.id AND m.state <> 'ended' ORDER BY m.starts_on DESC, m.id LIMIT 1)) AS club FROM people.person p WHERE p.id = ANY($1)) x
         WHERE club IS NOT NULL ORDER BY birth_date NULLS FIRST, id",
    )
    .bind(people)
    .fetch_all(db)
    .await?)
}

/// What this member can sign now. Not a paper that waits for the club to write down who may sign for a child: staff do that.
async fn at_club(db: &mut PgConnection, signer: Uuid, first: Uuid, club: &Club, class: Option<ForClass>) -> Result<Vec<signing::Covered>> {
    let needs_proof = signing::rule(&mut *db, club.id).await?.needs_proof;
    let all = match class {
        Some(class) => signing::covers_class(&mut *db, signer, first, club, class).await?,
        None => signing::covers(&mut *db, signer, first, club).await?,
    };
    let mut out = Vec::new();
    for p in all {
        if !signing::proof_missing(&mut *db, needs_proof, p.signed_as, signer, p.person, club.today()).await? {
            out.push(p);
        }
    }
    Ok(out)
}

/// A paper as a member reads it.
pub(super) fn paper(p: &signing::Covered) -> Paper {
    Paper {
        id: p.version,
        title: p.title.clone(),
        person_id: p.person,
        at_door: p.at_door,
        before: p.before.as_ref().map(|c| PaperFor { name: c.name.clone(), starts_at: c.starts_at, time_zone: c.time_zone.clone() }),
    }
}

pub async fn open(db: &mut PgConnection, signer: Uuid, people: &[Uuid]) -> Result<Vec<Paper>> {
    // A family is at one or two clubs, and each is read once.
    let mut at: HashMap<Uuid, Vec<signing::Covered>> = HashMap::new();
    let mut out = Vec::new();
    for (person, club) in clubs_of(&mut *db, people).await? {
        if !at.contains_key(&club) {
            let club = Club::read(&mut *db, club).await?;
            let papers = at_club(&mut *db, signer, signer, &club, None).await?;
            at.insert(club.id, papers);
        }
        let theirs = at[&club].iter().filter(|p| p.person == person);
        out.extend(theirs.map(paper));
    }
    Ok(out)
}

/// A link to the page for signing, for whoever is signed in. It is shown once, to them. For a class it has only what is
/// asked before that is booked.
pub async fn link(tx: &mut PgConnection, by: Asker<'_>, person: Uuid, class: Option<Uuid>) -> Result<Page> {
    let nothing = || Error::conflict("There is nothing to sign.");
    let (club, before) = match class {
        Some(class) => classes::asks_at(tx, class).await.map(|(club, asks)| (club, Some(asks)))?,
        None => (clubs_of(tx, &[person]).await?.pop().ok_or_else(nothing)?.1, None),
    };
    let club = Club::read(tx, club).await?;
    let mut papers = at_club(tx, by.person, person, &club, before).await?;
    if let Some(class) = before {
        let asked = documents::before_class(tx, club.id, person, class, club.today()).await?.0;
        papers.retain(|p| p.person == person && asked.iter().any(|a| a.template_version_id == p.version));
        if papers.len() < asked.len() {
            return Err(Error::conflict("You can't sign this paper here. Please talk to the front desk."));
        }
    }
    if !papers.iter().any(|p| p.person == person) {
        return Err(nothing());
    }
    give(tx, by, person, &club, &papers).await
}

/// The same for what a plan asks to be signed before a membership changes to it.
pub async fn link_for_plan(tx: &mut PgConnection, by: Asker<'_>, membership: Uuid, plan: Uuid) -> Result<Page> {
    let club: Uuid = sqlx::query_scalar("SELECT club_id FROM memberships.membership WHERE id = $1").bind(membership).fetch_one(&mut *tx).await?;
    let club = Club::read(tx, club).await?;
    let papers = signing::added_by_plan(tx, by.person, membership, plan).await?;
    let first = papers.first().ok_or_else(|| Error::conflict("There is nothing to sign."))?.person;
    if signing::rule(&mut *tx, club.id).await?.needs_proof {
        for p in &papers {
            if signing::proof_missing(&mut *tx, true, p.signed_as, by.person, p.person, club.today()).await? {
                return Err(Error::conflict("The front desk first has to write down who may sign for the child. Please talk to them."));
            }
        }
    }
    give(tx, by, first, &club, &papers).await
}

async fn give(tx: &mut PgConnection, by: Asker<'_>, person: Uuid, club: &Club, papers: &[signing::Covered]) -> Result<Page> {
    let (link, token) = (Uuid::now_v7(), auth::secret());
    let made = signing::Made {
        id: link,
        token_hash: auth::hash(&token),
        signer: by.person,
        actor: by.actor,
        handed: "by_hand",
        sent_to: None,
        expires_at: Utc::now() + Duration::minutes(MINUTES),
        // They have shown who they are already.
        asks_code: false,
    };
    signing::keep(tx, &made, papers, club.id).await?;
    let about = json!({ "count": papers.len(), "handed": "signed_in", "club_id": club.id });
    audit(tx, by.actor, "sign_link.made", ("sign_link", link), Some(person), None, Some(about)).await?;
    event(tx, by.actor, "sign_link.made", ("sign_link", link), 1, json!({ "person_id": person, "signer_id": by.person, "handed": "signed_in" })).await?;
    // The member signs inside their own pages, so it leads to nowhere else.
    Ok(Page { url: format!("/my/sign#{token}") })
}

/// A paper that was signed.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberPaper {
    id: Uuid,
    title: String,
    /// Who it is about.
    person_id: Uuid,
    /// By the clock of the club.
    signed_on: NaiveDate,
    signed_by: String,
    /// The last day it is good for. Null when it has none.
    good_until: Option<NaiveDate>,
    /// False when it was withdrawn and no longer counts.
    counts: bool,
    /// False for a paper that was signed before the club had Harbor.
    has_file: bool,
}

/// A member reads what is about them, what they signed for a child they may still sign for, and what they signed as the payer.
const MINE: &str = "d.signed_name IS NOT NULL AND (d.person_id = $1 OR (d.signer_person_id = $1 AND (d.signed_as = 'payer' OR d.person_id = ANY($2))))";

/// The papers that were signed, newest first.
#[utoipa::path(get, path = "/v1/me/documents/signed", operation_id = "listMySignedDocuments", tag = "Me", responses((status = 200, body = [MemberPaper]), (status = 401, body = Problem)))]
pub async fn signed(State(app): State<App>, me: Member) -> Result<Json<Vec<MemberPaper>>> {
    me.asks("documents")?;
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "sign_for").await?;
    let rows = sqlx::query_as(fixed(format!(
        "SELECT d.id, d.title, d.person_id, coalesce(platform.local(d.created_at, c.zone_moments, c.zone_offsets), d.created_at AT TIME ZONE 'UTC')::date AS signed_on, d.signed_name AS signed_by, d.good_until,
           NOT EXISTS (SELECT 1 FROM documents.withdrawal w WHERE w.document_id = d.id) AS counts, d.object_key IS NOT NULL AS has_file
         FROM documents.document d LEFT JOIN platform.club c ON c.id = d.club_id WHERE {MINE} ORDER BY d.created_at DESC, d.id DESC LIMIT 200"
    )))
    .bind(me.id)
    .bind(&people)
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(rows))
}

/// The PDF of a paper that was signed, as it was locked.
#[utoipa::path(get, path = "/v1/me/documents/{id}/file", operation_id = "downloadMyDocument", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "application/pdf"), (status = 404, body = Problem)))]
pub async fn file(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Response> {
    me.asks("documents")?;
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "sign_for").await?;
    let person: Option<Uuid> = sqlx::query_scalar(fixed(format!("SELECT d.person_id FROM documents.document d WHERE {MINE} AND d.id = $3")))
        .bind(me.id)
        .bind(&people)
        .bind(id)
        .fetch_optional(&mut *db)
        .await?;
    drop(db);
    let person = person.ok_or_else(|| Error::not_found("document"))?;
    let (title, bytes) = documents::locked_file(&app, id).await?;
    documents::opened(&app, &me.actor(), person, id).await?;
    let mut answer = documents::download(&format!("{title}.pdf"), documents::FILES, bytes)?;
    answer.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(answer)
}
