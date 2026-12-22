//! Signing: a link that works once, on a parent's phone or a screen at the desk, and a paper that never changes after.

use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Duration, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::Club;
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, audit, begun, event};
use crate::documents::{ADULT, Question, download, fill, home_club, locked_file, needed, print_of, values};
use crate::error::{Error, Problem, Result};
use crate::messages;
use crate::pdf::{self, Line};
use crate::people::age;

/// The code from a signing link, sent in `X-Harbor-Link` so that it is in no log.
pub struct SignLink(String);

impl FromRequestParts<App> for SignLink {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self> {
        parts.headers.get("x-harbor-link").and_then(|v| v.to_str().ok()).map(|v| Self(auth::hash(v))).ok_or_else(no_link)
    }
}

fn no_link() -> Error {
    Error::Told(Box::new(Problem { kind: "link_over".into(), status: 401, detail: "This link has run out. Ask the club for a new one.".into(), field: None }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewSignLink {
    /// Who signs. For a child, the first guardian who may sign for them when empty.
    pub signer_person_id: Option<Uuid>,
    /// Signed here and now on a screen at the desk, with you there.
    #[serde(default)]
    pub at_desk: bool,
    /// Harbor's own address as they will open it, such as https://harbor.example.com
    pub address: String,
    /// Also write to the signer with the link.
    #[serde(default)]
    pub send: bool,
    pub club_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SigningLink {
    /// Shown once. It opens the papers for whoever holds it.
    pub url: String,
    pub signer_person_id: Uuid,
    pub signer: String,
    /// What it covers, such as "Waiver for Leo Reyes".
    pub papers: Vec<String>,
    pub expires_at: DateTime<Utc>,
    /// Whether a message with it is on its way.
    pub sent: bool,
}

/// Who may sign for a person, best first.
async fn signers(db: &mut PgConnection, person: Uuid, today: NaiveDate) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT r.from_person_id FROM people.relationship r JOIN people.person p ON p.id = r.from_person_id
         WHERE r.to_person_id = $1 AND 'sign_for' = ANY(r.rights) AND p.status = 'active' AND (r.starts_on IS NULL OR r.starts_on <= $2) AND (r.ends_on IS NULL OR r.ends_on >= $2)
           AND (p.birth_date IS NULL OR p.birth_date <= $2::date - make_interval(years => $3))
         ORDER BY EXISTS (SELECT 1 FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL) DESC, r.created_at, r.id",
    )
    .bind(person)
    .bind(today)
    .bind(ADULT as i32)
    .fetch_all(db)
    .await?)
}

async fn born(db: &mut PgConnection, person: Uuid) -> Result<Option<NaiveDate>> {
    let row: Option<(Option<NaiveDate>,)> = sqlx::query_as("SELECT birth_date FROM people.person WHERE id = $1").bind(person).fetch_optional(db).await?;
    Ok(row.ok_or_else(|| Error::not_found("person"))?.0)
}

/// In what way this signer may sign this paper for this person, if at all.
async fn standing(db: &mut PgConnection, signer: Uuid, person: Uuid, by: &str, today: NaiveDate) -> Result<Option<&'static str>> {
    if by == "payer" {
        let payers: Vec<Uuid> = sqlx::query_scalar(
            "SELECT a.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account a ON a.id = m.account_id
             WHERE mp.person_id = $1 AND m.state <> 'ended'",
        )
        .bind(person)
        .fetch_all(db)
        .await?;
        return Ok(payers.contains(&signer).then_some("payer"));
    }
    let child = born(db, person).await?.and_then(|b| age(b, today)).is_some_and(|a| a < ADULT);
    if signer == person {
        return Ok((!child).then_some("self"));
    }
    Ok(signers(db, person, today).await?.contains(&signer).then_some("guardian"))
}

struct Covered {
    person: Uuid,
    version: Uuid,
    renew_months: Option<i32>,
    signed_as: &'static str,
    says: String,
}

/// Everything one signer has to sign: for themselves, and for everyone they may sign or pay for.
async fn covers(db: &mut PgConnection, signer: Uuid, first: Uuid, club: &Club) -> Result<Vec<Covered>> {
    let today = club.today();
    let mut people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT x.id FROM (SELECT $1::uuid AS id UNION SELECT $2::uuid UNION SELECT to_person_id FROM people.relationship WHERE from_person_id = $1 AND 'sign_for' = ANY(rights)
           UNION SELECT mp.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account a ON a.id = m.account_id
             WHERE a.person_id = $1 AND m.state <> 'ended') x JOIN people.person p ON p.id = x.id AND p.status = 'active' ORDER BY p.birth_date NULLS LAST, p.id",
    )
    .bind(signer)
    .bind(first)
    .fetch_all(&mut *db)
    .await?;
    people.sort_by_key(|p| *p != first);
    let mut needs = needed(&mut *db, club, &people, None, today).await?;
    let mut out = Vec::new();
    for person in people {
        for n in needs.remove(&person).unwrap_or_default() {
            if let Some(signed_as) = standing(&mut *db, signer, person, &n.signer, today).await? {
                let name: String =
                    sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *db).await?;
                out.push(Covered { person, version: n.template_version_id, renew_months: n.renew_months, signed_as, says: format!("{} for {name}", n.title) });
            }
        }
    }
    Ok(out)
}

/// Make a link for everything a person, or whoever signs for them, still has to sign.
#[utoipa::path(post, path = "/v1/people/{id}/sign-links", operation_id = "makeSignLink", tag = "Documents", params(("id" = Uuid, Path)), request_body = NewSignLink,
    responses((status = 201, body = SigningLink), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn make_link(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewSignLink>) -> Result<Answer> {
    caller.need("documents.write")?;
    let address = body.address.trim().trim_end_matches('/');
    if !(address.starts_with("https://") || address.starts_with("http://")) || address.len() > 300 || address.contains(char::is_whitespace) {
        return Err(Error::invalid("address", "Send Harbor's own address."));
    }
    let mut change = begun!(&app, &caller, &headers, &body, &format!("POST /v1/people/{id}/sign-links"));
    let tx = &mut change.tx;
    let club = body.club_id.or(home_club(tx, id).await?).ok_or_else(|| Error::invalid("club_id", "Choose a club."))?;
    let club = Club::read(tx, club).await?;
    let today = club.today();
    let child = born(tx, id).await?.and_then(|b| age(b, today)).is_some_and(|a| a < ADULT);
    let signer = match body.signer_person_id {
        Some(s) => s,
        None if child => {
            signers(tx, id, today).await?.first().copied().ok_or_else(|| Error::conflict("Nobody is recorded who can sign for them. Add a guardian first."))?
        }
        None => id,
    };
    let papers = covers(tx, signer, id, &club).await?;
    if papers.is_empty() {
        return Err(Error::conflict("There is nothing for them to sign."));
    }
    let (link, token, actor) = (Uuid::now_v7(), auth::secret(), caller.actor());
    let expires_at = Utc::now() + if body.at_desk { Duration::hours(1) } else { Duration::days(7) };
    sqlx::query("INSERT INTO documents.sign_link (id, token_hash, signer_person_id, made_by, at_desk, expires_at) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(link)
        .bind(auth::hash(&token))
        .bind(signer)
        .bind(&actor)
        .bind(body.at_desk)
        .bind(expires_at)
        .execute(&mut **tx)
        .await?;
    for p in &papers {
        sqlx::query(
            "INSERT INTO documents.link_item (link_id, person_id, template_version_id, signed_as, club_id, renew_months) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(link)
        .bind(p.person)
        .bind(p.version)
        .bind(p.signed_as)
        .bind(club.id)
        .bind(p.renew_months)
        .execute(&mut **tx)
        .await?;
    }
    // After the #, so the code never reaches a server log.
    let url = format!("{address}/sign#{token}");
    let name: String = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(signer).fetch_one(&mut **tx).await?;
    let says: Vec<String> = papers.into_iter().map(|p| p.says).collect();
    if body.send {
        let text = format!(
            "Hello {},\n\n{} asks you to sign:\n\n{}\n\nOpen this on your phone. It takes about two minutes, and there is nothing to install.\n\n{url}\n\nThe link works until {} and is for you only.",
            name.split_whitespace().next().unwrap_or_default(),
            club.name,
            says.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n"),
            crate::documents::long(club.clock(expires_at).date()),
        );
        messages::write_to(tx, signer, id, &format!("Please sign for {}", club.name), &text).await?;
    }
    audit(tx, &actor, "sign_link.made", ("sign_link", link), Some(id), None, Some(json!({ "papers": says.len(), "at_desk": body.at_desk, "sent": body.send })))
        .await?;
    event(tx, &actor, "sign_link.made", ("sign_link", link), 1, json!({ "person_id": id, "signer_id": signer })).await?;
    let made = SigningLink { url, signer_person_id: signer, signer: name, papers: says, expires_at, sent: body.send };
    // The kept answer to a repeat holds the link too, for a day. It is worth no more than the link itself.
    let answer = change.finish(&app, Answer { status: StatusCode::CREATED, version: None, body: serde_json::to_value(&made)? }).await?;
    if body.send {
        app.start(crate::app::Job::Send).await?;
    }
    Ok(answer)
}

#[derive(Serialize, ToSchema)]
pub struct PaperToSign {
    pub person_id: Uuid,
    pub template_version_id: Uuid,
    /// Who it is for.
    pub person: String,
    pub age: Option<u32>,
    /// `self`, `guardian` or `payer`.
    pub signed_as: String,
    pub title: String,
    /// The whole text, with every name filled in.
    pub body: String,
    pub questions: Vec<Question>,
    /// Send it back with the signature, to prove this is the text that was read.
    pub text_sha256: String,
    /// The signed copy, once it is signed.
    pub document_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct SignPage {
    pub club: String,
    pub signer: String,
    /// Signed at the desk, so the page belongs to the club's screen.
    pub at_desk: bool,
    pub finished: bool,
    pub papers: Vec<PaperToSign>,
}

#[derive(FromRow)]
struct LinkRow {
    id: Uuid,
    signer_person_id: Uuid,
    at_desk: bool,
    made_by: Value,
}

async fn find_link(db: &mut PgConnection, link: &SignLink) -> Result<LinkRow> {
    let row = sqlx::query_as(
        "UPDATE documents.sign_link SET opened_at = coalesce(opened_at, now()) WHERE token_hash = $1 AND expires_at > now() RETURNING id, signer_person_id, at_desk, made_by",
    )
    .bind(&link.0)
    .fetch_optional(db)
    .await?;
    row.ok_or_else(no_link)
}

async fn page(db: &mut PgConnection, link: &LinkRow) -> Result<SignPage> {
    #[derive(FromRow)]
    struct Item {
        person_id: Uuid,
        template_version_id: Uuid,
        signed_as: String,
        club_id: Option<Uuid>,
        document_id: Option<Uuid>,
        title: String,
        body: String,
        #[sqlx(json)]
        questions: Vec<Question>,
        person: String,
        birth_date: Option<NaiveDate>,
        /// What was signed, when it was.
        was: Option<String>,
    }
    let items: Vec<Item> = sqlx::query_as(
        "SELECT i.person_id, i.template_version_id, i.signed_as, i.club_id, i.document_id, v.title, v.body, v.questions, p.first_name || ' ' || p.last_name AS person, p.birth_date, d.body AS was
         FROM documents.link_item i JOIN documents.template_version v ON v.id = i.template_version_id JOIN people.person p ON p.id = i.person_id LEFT JOIN documents.document d ON d.id = i.document_id
         WHERE i.link_id = $1 ORDER BY p.birth_date DESC NULLS LAST, i.person_id, v.title",
    )
    .bind(link.id)
    .fetch_all(&mut *db)
    .await?;
    let (mut papers, mut at) = (Vec::new(), None);
    for i in items {
        let club = match i.club_id {
            Some(id) => Some(Club::read(&mut *db, id).await?),
            None => None,
        };
        let values = values(&mut *db, i.person_id, Some(link.signer_person_id), None, club.as_ref()).await?;
        let (title, body) = (fill(&i.title, &values), i.was.unwrap_or_else(|| fill(&i.body, &values)));
        let today = club.as_ref().map_or_else(|| Utc::now().date_naive(), Club::today);
        papers.push(PaperToSign {
            person_id: i.person_id,
            template_version_id: i.template_version_id,
            person: i.person,
            age: i.birth_date.and_then(|b| age(b, today)),
            signed_as: i.signed_as,
            text_sha256: print_of(&title, &body, &i.questions)?,
            title,
            body,
            questions: i.questions,
            document_id: i.document_id,
        });
        at = at.or(club.map(|c| c.name));
    }
    let signer = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(link.signer_person_id).fetch_one(db).await?;
    Ok(SignPage { club: at.unwrap_or_default(), signer, at_desk: link.at_desk, finished: papers.iter().all(|p| p.document_id.is_some()), papers })
}

/// What a signing link asks for. The code from the link goes in `X-Harbor-Link`.
#[utoipa::path(get, path = "/v1/sign", operation_id = "openSignLink", tag = "Signing", params(("X-Harbor-Link" = String, Header)),
    responses((status = 200, body = SignPage), (status = 401, body = Problem)))]
pub async fn open(State(app): State<App>, link: SignLink) -> Result<Json<SignPage>> {
    let mut db = app.pool.acquire().await?;
    let row = find_link(&mut db, &link).await?;
    Ok(Json(page(&mut db, &row).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Signature {
    pub person_id: Uuid,
    pub template_version_id: Uuid,
    /// From the paper that was read.
    pub text_sha256: String,
    /// The signer's name, as they write it.
    pub name: String,
    /// The signature as it was drawn: lines of points from 0 to 1. Empty when they typed it.
    #[schema(value_type = Option<Vec<Vec<Vec<f32>>>>)]
    pub drawn: Option<Vec<Line>>,
    /// Answers by the key of their question.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub answers: serde_json::Map<String, Value>,
    /// They said that they read it and agree.
    pub agreed: bool,
}

/// An answer in words, when it fits its question.
fn read_answer(q: &Question, value: &Value) -> Option<String> {
    match (q.kind.as_str(), value) {
        ("yes_no", Value::Bool(b)) => Some(if *b { "Yes" } else { "No" }.into()),
        ("text", Value::String(s)) if s.len() <= 5_000 => Some(s.trim().into()),
        ("choice", Value::String(s)) if q.choices.contains(s) => Some(s.clone()),
        ("date", Value::String(s)) => s.parse::<NaiveDate>().ok().map(|d| d.to_string()),
        ("number", Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// Where the signature came from, as the network told it. Kept short, since anyone can write a header.
fn came_from(headers: &HeaderMap) -> Value {
    let read = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(|v| v.chars().take(300).collect::<String>());
    json!({ "address": read("x-forwarded-for"), "device": read("user-agent") })
}

/// Sign one paper of a link. The same paper is signed once, however often this is sent.
#[utoipa::path(post, path = "/v1/sign", operation_id = "signPaper", tag = "Signing", params(("X-Harbor-Link" = String, Header)), request_body = Signature,
    responses((status = 200, body = SignPage), (status = 401, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn sign(State(app): State<App>, link: SignLink, headers: HeaderMap, Json(body): Json<Signature>) -> Result<Json<SignPage>> {
    let name = body.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.chars().count() < 2 || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Write your full name."));
    }
    if !body.agreed {
        return Err(Error::invalid("agreed", "Tick that you have read it and agree."));
    }
    let points: usize = body.drawn.iter().flatten().map(Vec::len).sum();
    if body.drawn.is_some() && !(2..=20_000).contains(&points) {
        return Err(Error::invalid("drawn", "Draw your signature again, or type it."));
    }
    let mut tx = app.pool.begin().await?;
    let link = find_link(&mut tx, &link).await?;
    #[derive(FromRow)]
    struct Item {
        signed_as: String,
        club_id: Option<Uuid>,
        renew_months: Option<i32>,
        document_id: Option<Uuid>,
    }
    let item: Option<Item> =
        sqlx::query_as("SELECT signed_as, club_id, renew_months, document_id FROM documents.link_item WHERE link_id = $1 AND person_id = $2 AND template_version_id = $3 FOR UPDATE")
            .bind(link.id)
            .bind(body.person_id)
            .bind(body.template_version_id)
            .fetch_optional(&mut *tx)
            .await?;
    let item = item.ok_or_else(|| Error::not_found("paper in this link"))?;
    if item.document_id.is_some() {
        let page = page(&mut tx, &link).await?;
        tx.commit().await?;
        return Ok(Json(page));
    }
    let club = match item.club_id {
        Some(id) => Some(Club::read(&mut tx, id).await?),
        None => None,
    };
    let today = club.as_ref().map_or_else(|| Utc::now().date_naive(), Club::today);
    // The right to sign may have ended since the link was made.
    let by = if item.signed_as == "payer" { "payer" } else { "self" };
    if standing(&mut tx, link.signer_person_id, body.person_id, by, today).await? != Some(item.signed_as.as_str()) {
        return Err(Error::conflict("You can no longer sign this for them. Ask the club."));
    }
    let now_reads = page(&mut tx, &link).await?;
    let paper = now_reads
        .papers
        .into_iter()
        .find(|p| p.person_id == body.person_id && p.template_version_id == body.template_version_id)
        .ok_or_else(|| Error::not_found("paper"))?;
    if paper.text_sha256 != body.text_sha256 {
        return Err(Error::conflict("Something in this paper changed since you opened it. Read it again."));
    }
    let mut answers = Vec::new();
    for q in &paper.questions {
        let given = body.answers.get(&q.key).filter(|v| !v.is_null() && v.as_str() != Some(""));
        let Some(value) = given else {
            if q.needed {
                return Err(Error::invalid(&q.key, format!("Answer \"{}\".", q.label)));
            }
            continue;
        };
        let words = read_answer(q, value).ok_or_else(|| Error::invalid(&q.key, format!("Answer \"{}\" again.", q.label)))?;
        answers.push((q, value, words));
    }

    let (id, now) = (Uuid::now_v7(), Utc::now());
    let from = came_from(&headers);
    let there = club.as_ref().map_or_else(String::new, |c| format!("{} at the club, ", c.clock(now).format("%B %-d, %Y %H:%M")));
    let relation = match item.signed_as.as_str() {
        "guardian" => format!("{}, as the person who may sign for them", paper.person),
        "payer" => format!("{}, as the person who pays", paper.person),
        _ => paper.person.clone(),
    };
    let mut signing = vec![
        ("Signed by".to_string(), name.clone()),
        ("On record as".into(), now_reads.signer.clone()),
        ("For".into(), relation),
        ("When".into(), format!("{there}{} UTC", now.format("%Y-%m-%d %H:%M:%S"))),
        (
            "How".into(),
            if link.at_desk {
                format!("On a screen at the desk, with {}", link.made_by["name"].as_str().unwrap_or("staff"))
            } else {
                "With a link sent to them, which works once".into()
            },
        ),
    ];
    for (label, key) in [("Address", "address"), ("Device", "device")] {
        if let Some(v) = from[key].as_str() {
            signing.push((label.into(), v.into()));
        }
    }
    signing.push(("Paper".into(), id.to_string()));
    let printed =
        answers.iter().map(|(q, _, words)| (q.label.clone(), if q.health { "Answered. Kept apart from this paper.".into() } else { words.clone() })).collect();
    let bytes = pdf::write(&pdf::Paper {
        title: &paper.title,
        club: club.as_ref().map_or("", |c| &c.name),
        body: &paper.body,
        answers: printed,
        signing,
        signature: Some((&name, body.drawn.as_deref())),
        made_at: now,
        foot: &format!("Text fingerprint {}", paper.text_sha256),
    })?;
    let key = format!("documents/signed/{id}.pdf");
    app.files.put(&key, bytes.clone()).await?;
    sqlx::query(
        "INSERT INTO documents.document (id, person_id, club_id, template_version_id, kind, title, body, text_sha256, object_key, file_sha256, size_bytes, signer_person_id, signed_name, drawn,
           signed_as, signed_through, signed_from, witnessed_by, sign_link_id, good_until, created_at)
         SELECT $1, $2, $3, $4, t.kind, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20
         FROM documents.template_version v JOIN documents.template t ON t.id = v.template_id WHERE v.id = $4",
    )
    .bind(id)
    .bind(body.person_id)
    .bind(item.club_id)
    .bind(body.template_version_id)
    .bind(&paper.title)
    .bind(&paper.body)
    .bind(&paper.text_sha256)
    .bind(&key)
    .bind(hex::encode(Sha256::digest(&bytes)))
    .bind(bytes.len() as i64)
    .bind(link.signer_person_id)
    .bind(&name)
    .bind(body.drawn.as_ref().map(sqlx::types::Json))
    .bind(&item.signed_as)
    .bind(if link.at_desk { "desk" } else { "link" })
    .bind(&from)
    .bind(link.at_desk.then_some(&link.made_by))
    .bind(link.id)
    .bind(item.renew_months.and_then(|m| today.checked_add_months(Months::new(m as u32))))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    for (q, value, _) in &answers {
        sqlx::query("INSERT INTO documents.answer (document_id, question, label, type, value, health) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(id)
            .bind(&q.key)
            .bind(&q.label)
            .bind(&q.kind)
            .bind(value)
            .bind(q.health)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE documents.link_item SET document_id = $4 WHERE link_id = $1 AND person_id = $2 AND template_version_id = $3")
        .bind(link.id)
        .bind(body.person_id)
        .bind(body.template_version_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE documents.sign_link SET finished_at = now() WHERE id = $1 AND NOT EXISTS (SELECT 1 FROM documents.link_item WHERE link_id = $1 AND document_id IS NULL)")
        .bind(link.id)
        .execute(&mut *tx)
        .await?;
    let actor = json!({ "kind": "person", "id": link.signer_person_id, "name": now_reads.signer });
    audit(&mut tx, &actor, "document.signed", ("document", id), Some(body.person_id), None, Some(json!({ "title": paper.title }))).await?;
    event(&mut tx, &actor, "document.signed", ("document", id), 1, json!({ "person_id": body.person_id, "club_id": item.club_id })).await?;
    let page = page(&mut tx, &link).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(page))
}

/// The signer's own copy of what they signed with this link.
#[utoipa::path(get, path = "/v1/sign/copies/{id}", operation_id = "readSignedCopy", tag = "Signing", params(("id" = Uuid, Path), ("X-Harbor-Link" = String, Header)),
    responses((status = 200, content_type = "application/pdf", body = Vec<u8>), (status = 401, body = Problem)))]
pub async fn copy(State(app): State<App>, link: SignLink, Path(id): Path<Uuid>) -> Result<Response> {
    let row = find_link(&mut *app.pool.acquire().await?, &link).await?;
    let own: Option<(Uuid,)> = sqlx::query_as("SELECT document_id FROM documents.link_item WHERE link_id = $1 AND document_id = $2")
        .bind(row.id)
        .bind(id)
        .fetch_optional(&app.pool)
        .await?;
    own.ok_or_else(|| Error::not_found("copy"))?;
    let (title, bytes) = locked_file(&app, id).await?;
    Ok(download(&format!("{title}.pdf"), "application/pdf", bytes, false))
}
