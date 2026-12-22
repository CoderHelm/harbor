//! Signing: a link that works once, on a parent's phone or a screen at the desk, and a paper that never changes after.

use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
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

use crate::access::{AtClub, Club};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, audit, begun, event};
use crate::documents::{Question, download, fill, home_club, locked_file, needed, print_of, values};
use crate::error::{Error, Problem, Result};
use crate::messages;
use crate::messages::facts::{self, Facts, Happened, To, tame};
use crate::messages::prepare::{self, write_now};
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
    /// Write to the signer with the link. Harbor then shows it to nobody else.
    #[serde(default)]
    pub send: bool,
    pub club_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SigningLink {
    /// Shown once, and never when Harbor sends it. It opens the papers for whoever holds it.
    pub url: Option<String>,
    /// This is the answer to a repeat. What is shown once is no longer in it.
    pub shown_before: bool,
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
           AND people.is_adult(p)
         ORDER BY EXISTS (SELECT 1 FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL) DESC, r.created_at, r.id",
    )
    .bind(person)
    .bind(today)
    .fetch_all(db)
    .await?)
}

/// Whether somebody signs for themselves. Only a birth date or the word of staff shows it, and where neither does,
/// nobody knows: that is the empty answer.
async fn signs_alone(db: &mut PgConnection, person: Uuid) -> Result<Option<bool>> {
    let row: Option<(Option<bool>,)> =
        sqlx::query_as("SELECT CASE WHEN birth_date IS NOT NULL THEN people.of_age(birth_date) ELSE adult_said END FROM people.person WHERE id = $1")
            .bind(person)
            .fetch_optional(db)
            .await?;
    Ok(row.ok_or_else(|| Error::not_found("person"))?.0)
}

/// The same as a yes or a no, or the reason why it has to be settled first.
fn settled(alone: Option<bool>) -> Result<bool> {
    alone.ok_or_else(|| Error::invalid("adult", "Harbor does not know whether they are an adult. Write down their birth date, or say so here."))
}

/// In what way this signer may sign this paper for this person, if at all.
async fn standing(db: &mut PgConnection, signer: Uuid, person: Uuid, by: &str, today: NaiveDate) -> Result<Option<&'static str>> {
    let open: Option<(bool, bool)> = sqlx::query_as(
        "SELECT s.status = 'active' AND people.is_adult(s), p.status = 'active' FROM people.person s, people.person p WHERE s.id = $1 AND p.id = $2",
    )
    .bind(signer)
    .bind(person)
    .fetch_optional(&mut *db)
    .await?;
    if open.is_none_or(|(_, person)| !person) {
        return Ok(None);
    }
    if by == "payer" {
        if open.is_some_and(|(signer, _)| !signer) {
            return Ok(None);
        }
        let payers: Vec<Uuid> = sqlx::query_scalar(
            "SELECT a.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account a ON a.id = m.account_id
             WHERE mp.person_id = $1 AND m.state <> 'ended'",
        )
        .bind(person)
        .fetch_all(db)
        .await?;
        return Ok(payers.contains(&signer).then_some("payer"));
    }
    let alone = signs_alone(&mut *db, person).await? == Some(true);
    if signer == person {
        return Ok(alone.then_some("self"));
    }
    // A right to sign for a child is over the day the child is grown up.
    if alone {
        return Ok(None);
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
    let alone = signs_alone(tx, id).await?;
    let signer = match (body.signer_person_id, alone) {
        (Some(s), _) if s != id => s,
        (_, Some(true)) => id,
        _ => match signers(tx, id, today).await?.first() {
            Some(guardian) if body.signer_person_id.is_none() => *guardian,
            _ => {
                settled(alone)?;
                return Err(Error::conflict("They are a child. A guardian who may sign for them has to be recorded first."));
            }
        },
    };
    let handed = if body.at_desk {
        "desk"
    } else if body.send {
        "email"
    } else {
        "by_hand"
    };
    if handed == "by_hand" && !rule(tx, club.id).await?.links_by_hand {
        return Err(Error::conflict("This club lets Harbor send every link. Send it by email, or let them sign at the desk."));
    }
    let papers = covers(tx, signer, id, &club).await?;
    if papers.is_empty() {
        return Err(Error::conflict("There is nothing for them to sign."));
    }
    let (link, token, actor) = (Uuid::now_v7(), auth::secret(), caller.actor());
    let expires_at = Utc::now() + if body.at_desk { Duration::hours(1) } else { Duration::days(7) };
    // A link that Harbor sends leads to Harbor's own address, whatever a program asked for.
    let own = if handed == "email" { prepare::setup(tx).await?.address } else { Some(address.to_string()) };
    let address = own.ok_or_else(|| Error::conflict("Harbor does not know its own address yet. Write it down under Messages, Setup."))?;
    // After the #, so the code never reaches a server log.
    let url = format!("{address}/sign#{token}");
    let name: String = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(signer).fetch_one(&mut **tx).await?;
    let says: Vec<String> = papers.iter().map(|p| p.says.clone()).collect();
    let sent_to = if handed == "email" {
        let whom = names_of(tx, papers.iter().map(|p| p.person)).await?;
        let mail = letter(signer, id, &whom, &says, &club, expires_at, Some(url.clone()));
        Some(write_now(tx, if signer == id { "paper_to_sign" } else { "guardian_asked" }, &mail).await?)
    } else {
        None
    };
    sqlx::query("INSERT INTO documents.sign_link (id, token_hash, signer_person_id, made_by, handed, sent_to, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(link)
        .bind(auth::hash(&token))
        .bind(signer)
        .bind(&actor)
        .bind(handed)
        .bind(&sent_to)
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
    let sent = sent_to.is_some();
    audit(tx, &actor, "sign_link.made", ("sign_link", link), Some(id), None, Some(json!({ "papers": says.len(), "handed": handed }))).await?;
    event(tx, &actor, "sign_link.made", ("sign_link", link), 1, json!({ "person_id": id, "signer_id": signer, "handed": handed })).await?;
    let made = SigningLink { url: (!sent).then_some(url), shown_before: false, signer_person_id: signer, signer: name, papers: says, expires_at, sent };
    let answer = change.finish_once(&app, Answer { status: StatusCode::CREATED, version: None, body: serde_json::to_value(&made)? }, &["url"]).await?;
    if sent {
        app.start(crate::app::Job::Send).await?;
    }
    Ok(answer)
}

/// The people papers are for, by first name.
async fn names_of(db: &mut PgConnection, people: impl Iterator<Item = Uuid>) -> Result<Vec<String>> {
    let all: Vec<Uuid> = people.collect();
    Ok(sqlx::query_scalar("SELECT coalesce(preferred_name, first_name) FROM people.person WHERE id = ANY($1) ORDER BY birth_date DESC NULLS LAST, id")
        .bind(all)
        .fetch_all(db)
        .await?)
}

/// What a message about papers can say.
fn letter(signer: Uuid, about: Uuid, whom: &[String], papers: &[String], club: &Club, until: DateTime<Utc>, url: Option<String>) -> Facts {
    let mut f = Facts::new(Some(club.id), To::Person(signer), Some(about));
    f.say("papers", papers.iter().map(|p| format!("- {}", tame(p))).collect::<Vec<_>>().join("\n"));
    f.say("for_whom", facts::names(whom.iter().map(|n| tame(n)).collect()));
    f.say("works_until", crate::documents::long(club.clock(until).date()));
    if let Some(url) = url {
        f.links.insert("sign".into(), url);
    }
    f
}

/// A reminder brings a new link for what is still open, and a finished one brings a link to the signed copies.
pub async fn facts(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    #[derive(FromRow)]
    struct Before {
        signer_person_id: Uuid,
        made_by: Value,
        club_id: Uuid,
        people: Vec<Uuid>,
        papers: Vec<String>,
    }
    let copy = e.kind == "sign_link.finished";
    let before: Option<Before> = sqlx::query_as(
        "SELECT l.signer_person_id, l.made_by, i.club_id, i.people, i.papers FROM documents.sign_link l
         CROSS JOIN LATERAL (SELECT (array_agg(li.club_id))[1] AS club_id, array_agg(li.person_id ORDER BY p.birth_date DESC NULLS LAST) AS people,
             array_agg(v.title || ' for ' || p.first_name || ' ' || p.last_name ORDER BY p.birth_date DESC NULLS LAST) AS papers
           FROM documents.link_item li JOIN documents.template_version v ON v.id = li.template_version_id JOIN people.person p ON p.id = li.person_id
           WHERE li.link_id = l.id AND li.club_id IS NOT NULL AND (li.document_id IS NOT NULL) = $2) i
         WHERE l.id = $1 AND l.purpose = 'sign' AND l.ended_at IS NULL AND (l.finished_at IS NOT NULL) = $2 AND i.club_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM documents.sign_link n WHERE n.after_link = l.id AND n.purpose = $3)",
    )
    .bind(e.subject_id)
    .bind(copy)
    .bind(if copy { "copy" } else { "sign" })
    .fetch_optional(&mut *db)
    .await?;
    let Some(b) = before else { return Ok(None) };
    let club = Club::read(&mut *db, b.club_id).await?;
    let until = Utc::now() + if copy { Duration::days(30) } else { Duration::days(7) };
    let whom = names_of(&mut *db, b.people.iter().copied()).await?;
    let (_, to) = messages::reader(&mut *db, b.signer_person_id, "email", Some(&club)).await?;
    let mut url = None;
    if let (Some(to), Some(address)) = (to, prepare::setup(&mut *db).await?.address) {
        let (link, token) = (Uuid::now_v7(), auth::secret());
        sqlx::query("INSERT INTO documents.sign_link (id, token_hash, signer_person_id, made_by, handed, sent_to, purpose, after_link, expires_at) VALUES ($1, $2, $3, $4, 'email', $5, $6, $7, $8)")
            .bind(link)
            .bind(auth::hash(&token))
            .bind(b.signer_person_id)
            .bind(&b.made_by)
            .bind(to)
            .bind(if copy { "copy" } else { "sign" })
            .bind(e.subject_id)
            .bind(until)
            .execute(&mut *db)
            .await?;
        if !copy {
            sqlx::query(
                "INSERT INTO documents.link_item (link_id, person_id, template_version_id, signed_as, club_id, renew_months)
                 SELECT $1, person_id, template_version_id, signed_as, club_id, renew_months FROM documents.link_item WHERE link_id = $2 AND document_id IS NULL",
            )
            .bind(link)
            .bind(e.subject_id)
            .execute(&mut *db)
            .await?;
        }
        url = Some(format!("{address}/sign#{token}"));
    }
    Ok(Some(letter(b.signer_person_id, b.people[0], &whom, &b.papers, &club, until, url)))
}

/// What a club chose about links to sign.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SigningRule {
    pub club_id: Uuid,
    /// Staff may copy a link and pass it on. Otherwise Harbor sends it, or it is signed at the desk.
    pub links_by_hand: bool,
    pub version: i32,
}

pub async fn rule(db: &mut PgConnection, club: Uuid) -> Result<SigningRule> {
    let own = sqlx::query_as("SELECT club_id, links_by_hand, version FROM documents.club_rule WHERE club_id = $1").bind(club).fetch_optional(db).await?;
    Ok(own.unwrap_or(SigningRule { club_id: club, links_by_hand: true, version: 0 }))
}

/// How a club hands over links to sign.
#[utoipa::path(get, path = "/v1/document-rules", operation_id = "readSigningRule", tag = "Documents", params(AtClub), responses((status = 200, body = SigningRule)))]
pub async fn read_rule(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<SigningRule>> {
    caller.need_at("documents.read", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    Club::read(&mut db, q.club_id).await?;
    Ok(Json(rule(&mut db, q.club_id).await?))
}

/// Change how a club hands over links to sign. Send back the version you read, or 0 when it never chose.
#[utoipa::path(put, path = "/v1/document-rules", operation_id = "changeSigningRule", tag = "Documents", request_body = SigningRule,
    responses((status = 200, body = SigningRule), (status = 412, body = Problem)))]
pub async fn save_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<SigningRule>) -> Result<Answer> {
    caller.need_at("settings.manage", body.club_id)?;
    let mut change = begun!(&app, &caller, &headers, &body, "PUT /v1/document-rules");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let before = rule(tx, body.club_id).await?;
    let saved: Option<SigningRule> = sqlx::query_as(
        "INSERT INTO documents.club_rule (club_id, links_by_hand) SELECT $1, $2 WHERE $3 = 0 OR EXISTS (SELECT 1 FROM documents.club_rule WHERE club_id = $1)
         ON CONFLICT (club_id) DO UPDATE SET links_by_hand = excluded.links_by_hand, version = documents.club_rule.version + 1, updated_at = now()
           WHERE documents.club_rule.version = $3 RETURNING club_id, links_by_hand, version",
    )
    .bind(body.club_id)
    .bind(body.links_by_hand)
    .bind(body.version)
    .fetch_optional(&mut **tx)
    .await?;
    let saved = saved.ok_or_else(Error::stale)?;
    let actor = caller.actor();
    audit(tx, &actor, "signing_rule.changed", ("club", body.club_id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&saved)?)).await?;
    event(tx, &actor, "signing_rule.changed", ("club", body.club_id), saved.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, saved.version, &saved)?).await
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
    /// The link whose papers it shows.
    shows: Uuid,
    signer_person_id: Uuid,
    handed: String,
    sent_to: Option<String>,
    made_by: Value,
}
impl LinkRow {
    /// How it reached whoever signed, as the paper says it.
    fn how(&self) -> String {
        let by = self.made_by["name"].as_str().unwrap_or("staff");
        match (self.handed.as_str(), &self.sent_to) {
            ("desk", _) => format!("On a screen at the desk, with {by}"),
            ("email", Some(to)) => format!("With a link that Harbor sent to {to}, asked for by {by}"),
            _ => format!("With a link that {by} passed on by hand. Harbor did not send it and cannot say who it was given to"),
        }
    }
}

async fn find_link(db: &mut PgConnection, link: &SignLink) -> Result<LinkRow> {
    let row = sqlx::query_as(
        "UPDATE documents.sign_link SET opened_at = coalesce(opened_at, now()) WHERE token_hash = $1 AND expires_at > now() AND ended_at IS NULL RETURNING id, CASE purpose WHEN 'copy' THEN after_link ELSE id END AS shows, signer_person_id, handed, sent_to, made_by",
    )
    .bind(&link.0)
    .fetch_optional(db)
    .await?;
    row.ok_or_else(no_link)
}

/// Who a paper asks for, from how it is signed.
fn asked_of(signed_as: &str) -> &'static str {
    if signed_as == "payer" { "payer" } else { "self" }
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
    .bind(link.shows)
    .fetch_all(&mut *db)
    .await?;
    let (mut papers, mut at) = (Vec::new(), None);
    for i in items {
        let club = match i.club_id {
            Some(id) => Some(Club::read(&mut *db, id).await?),
            None => None,
        };
        let today = club.as_ref().map_or_else(|| Utc::now().date_naive(), Club::today);
        // Whoever may no longer sign for somebody no longer reads their papers either, signed or not.
        if standing(&mut *db, link.signer_person_id, i.person_id, asked_of(&i.signed_as), today).await? != Some(i.signed_as.as_str()) {
            continue;
        }
        let values = values(&mut *db, i.person_id, Some(link.signer_person_id), None, club.as_ref()).await?;
        let (title, body) = (fill(&i.title, &values), i.was.unwrap_or_else(|| fill(&i.body, &values)));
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
    if papers.is_empty() {
        return Err(no_link());
    }
    let signer = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(link.signer_person_id).fetch_one(db).await?;
    Ok(SignPage { club: at.unwrap_or_default(), signer, at_desk: link.handed == "desk", finished: papers.iter().all(|p| p.document_id.is_some()), papers })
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
            .bind(link.shows)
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
    if standing(&mut tx, link.signer_person_id, body.person_id, asked_of(&item.signed_as), today).await? != Some(item.signed_as.as_str()) {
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
        ("How".into(), link.how()),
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
    .bind(&link.handed)
    .bind(&from)
    .bind((link.handed == "desk").then_some(&link.made_by))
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
    // Long enough to save a copy. A screen at the desk is somebody else's a moment later.
    let open_for = if link.handed == "desk" { 5 } else { 30 };
    let finished = sqlx::query("UPDATE documents.sign_link SET finished_at = now(), expires_at = least(expires_at, now() + make_interval(mins => $2)) WHERE id = $1 AND NOT EXISTS (SELECT 1 FROM documents.link_item WHERE link_id = $1 AND document_id IS NULL)")
        .bind(link.id)
        .bind(open_for)
        .execute(&mut *tx)
        .await?;
    let actor = json!({ "kind": "person", "id": link.signer_person_id, "name": now_reads.signer });
    audit(&mut tx, &actor, "document.signed", ("document", id), Some(body.person_id), None, Some(json!({ "title": paper.title }))).await?;
    event(&mut tx, &actor, "document.signed", ("document", id), 1, json!({ "person_id": body.person_id, "club_id": item.club_id })).await?;
    if finished.rows_affected() > 0 {
        event(&mut tx, &actor, "sign_link.finished", ("sign_link", link.id), 2, json!({ "signer_id": link.signer_person_id, "club_id": item.club_id })).await?;
    }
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
    let mut db = app.pool.acquire().await?;
    let own: Option<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT person_id, signed_as, club_id FROM documents.link_item WHERE link_id = $1 AND document_id = $2")
            .bind(row.shows)
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    let (person, signed_as, club) = own.ok_or_else(|| Error::not_found("copy"))?;
    let today = match club {
        Some(club) => Club::read(&mut db, club).await?.today(),
        None => Utc::now().date_naive(),
    };
    if standing(&mut db, row.signer_person_id, person, asked_of(&signed_as), today).await? != Some(signed_as.as_str()) {
        return Err(Error::not_found("copy"));
    }
    drop(db);
    let (title, bytes) = locked_file(&app, id).await?;
    Ok(download(&format!("{title}.pdf"), "application/pdf", bytes, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paper_says_exactly_how_the_link_came() {
        let link = |handed: &str, to: Option<&str>| LinkRow {
            id: Uuid::nil(),
            shows: Uuid::nil(),
            signer_person_id: Uuid::nil(),
            handed: handed.into(),
            sent_to: to.map(Into::into),
            made_by: json!({ "name": "Marta Quill" }),
        };
        assert_eq!(link("email", Some("ada@example.com")).how(), "With a link that Harbor sent to ada@example.com, asked for by Marta Quill");
        assert!(link("by_hand", None).how().contains("Marta Quill passed on by hand"));
        assert_eq!(link("desk", None).how(), "On a screen at the desk, with Marta Quill");
    }
}
