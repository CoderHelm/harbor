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
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::{self, AtClub, Club};
use crate::address::Address;
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, Secret, audit, begin_change, event, looked};
use crate::developer::limits::{self, Limit};
use crate::documents::{
    self, BeforeClass, Booked, FILES, ForClass, Question, club_for, download, fill, locked_file, needed, needed_for_classes, print_of, values,
};
use crate::error::{Error, Problem, Result, Sent};
use crate::messages;
use crate::messages::facts::{self, Facts, Happened, To, tame};
use crate::messages::prepare::{self, write_now};
use crate::pdf::{self, Line};
use crate::people::{self, age};

/// The words somebody agrees to before the first signature, where a club has none of its own.
const ELECTRONIC: &str = "You can sign here, on this screen, instead of on paper. Your signature is just as valid.\n\n- You can sign on paper instead. Ask the club, it is free.\n- You can save a copy as soon as you have signed, and ask the club for one at any time.\n- To read it you need a phone or computer that can open PDF files.\n- You can change your mind at any time before you sign. Anything you have already signed stays signed.";
/// Links nobody made, tried from one address.
const GUESSES: Limit = Limit { name: "sign-guess", most: 20, seconds: 900 };
/// Codes sent for one link.
const CODES: Limit = Limit { name: "sign-code", most: 5, seconds: 3600 };
const TRIES: i32 = 5;
const MINUTES: i64 = 10;

/// The code from a signing link, sent in `X-Harbor-Link` so that it is in no log.
pub struct SignLink {
    token: String,
    /// Given to the browser that typed the code in.
    pass: Option<String>,
    from: String,
}

impl FromRequestParts<App> for SignLink {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self> {
        let Address(from) = Address::of(parts);
        let read = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok()).map(auth::hash);
        Ok(Self { token: read("x-harbor-link").ok_or_else(no_link)?, pass: read("x-harbor-pass"), from })
    }
}

fn no_link() -> Error {
    Error::Told(Box::new(Problem {
        kind: "link_over".into(),
        status: 401,
        detail: "This link has expired. Ask the club for a new one.".into(),
        field: None,
        blocked_by: None,
    }))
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
    /// Also what has to be signed before this is booked.
    pub before: Option<ForClass>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SigningLink {
    /// Shown once, and never when Harbor sends it. It opens the papers for whoever holds it.
    pub url: Option<Secret>,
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
    alone.ok_or_else(|| Error::invalid("adult", "Harbor doesn't know whether this person is an adult. Add their birth date, or confirm it here."))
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

/// The day it is where a paper is signed.
async fn day(db: &mut PgConnection, club: Option<&Club>) -> Result<NaiveDate> {
    Ok(match club {
        Some(club) => club.today(),
        None => crate::db::today(db, None).await?,
    })
}

/// Whether a paper for this child waits until staff write down how they know who may sign.
pub(crate) async fn proof_missing(db: &mut PgConnection, needs_proof: bool, signed_as: &str, signer: Uuid, person: Uuid, today: NaiveDate) -> Result<bool> {
    if !needs_proof || signed_as != "guardian" {
        return Ok(false);
    }
    Ok(sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM people.relationship r JOIN documents.right_proof p ON p.relationship_id = r.id WHERE r.from_person_id = $1 AND r.to_person_id = $2
           AND 'sign_for' = ANY(r.rights) AND (r.starts_on IS NULL OR r.starts_on <= $3) AND (r.ends_on IS NULL OR r.ends_on >= $3))",
    )
    .bind(signer)
    .bind(person)
    .bind(today)
    .fetch_one(db)
    .await?)
}

pub(crate) struct Covered {
    pub person: Uuid,
    pub version: Uuid,
    pub title: String,
    pub renew_months: Option<i32>,
    pub signed_as: &'static str,
    /// Whoever it is about is not let in without it.
    pub at_door: bool,
    /// The class that asks for it, when nothing else does.
    pub before: Option<Booked>,
    says: String,
}

/// Everything one signer has to sign: for themselves, and for everyone they may sign or pay for.
pub(crate) async fn covers(db: &mut PgConnection, signer: Uuid, first: Uuid, club: &Club) -> Result<Vec<Covered>> {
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
    let mut classes = needed_for_classes(&mut *db, club, &people, today).await?;
    let mut out: Vec<Covered> = Vec::new();
    for person in people {
        let always = needs.remove(&person).unwrap_or_default().into_iter().filter(|n| n.why != "age_unknown").map(|n| {
            let at_door = n.stops_entry;
            (BeforeClass { template_version_id: n.template_version_id, title: n.title, signer: n.signer, renew_months: n.renew_months }, at_door, None)
        });
        let theirs = classes.extract_if(.., |(who, ..)| *who == person).map(|(_, paper, class)| (paper, false, Some(class)));
        for (paper, at_door, before) in always.chain(theirs).collect::<Vec<_>>() {
            if out.iter().any(|o| o.person == person && o.version == paper.template_version_id) {
                continue;
            }
            if let Some(signed_as) = standing(&mut *db, signer, person, &paper.signer, today).await? {
                out.push(covered(&mut *db, person, paper, signed_as, at_door, before).await?);
            }
        }
    }
    Ok(out)
}

/// What a plan asks this payer to have signed, beyond what waits anyway, before a membership changes to it.
pub(crate) async fn added_by_plan(tx: &mut PgConnection, signer: Uuid, membership: Uuid, plan: Uuid) -> Result<Vec<Covered>> {
    let club: Uuid = sqlx::query_scalar("SELECT club_id FROM memberships.membership WHERE id = $1").bind(membership).fetch_one(&mut *tx).await?;
    let club = Club::read(&mut *tx, club).await?;
    let now: Vec<(Uuid, Uuid)> = covers(&mut *tx, signer, signer, &club).await?.into_iter().map(|p| (p.person, p.version)).collect();
    // Asked as if it was on that plan already. It never is outside of this look.
    let mut look = tx.begin().await?;
    sqlx::query("UPDATE memberships.membership SET plan_id = $2 WHERE id = $1").bind(membership).bind(plan).execute(&mut *look).await?;
    let then = covers(&mut look, signer, signer, &club).await?;
    look.rollback().await?;
    Ok(then.into_iter().filter(|p| !now.contains(&(p.person, p.version))).collect())
}

/// The same, with what somebody has to sign before they book a class.
pub(crate) async fn covers_class(db: &mut PgConnection, signer: Uuid, person: Uuid, club: &Club, class: ForClass) -> Result<Vec<Covered>> {
    let mut out = covers(&mut *db, signer, person, club).await?;
    for paper in documents::before_class(&mut *db, club.id, person, class, club.today()).await?.0 {
        if out.iter().any(|c| c.person == person && c.version == paper.template_version_id) {
            continue;
        }
        if let Some(signed_as) = standing(&mut *db, signer, person, &paper.signer, club.today()).await? {
            out.push(covered(&mut *db, person, paper, signed_as, false, None).await?);
        }
    }
    Ok(out)
}

async fn covered(db: &mut PgConnection, person: Uuid, paper: BeforeClass, signed_as: &'static str, at_door: bool, before: Option<Booked>) -> Result<Covered> {
    let BeforeClass { template_version_id: version, title, renew_months, .. } = paper;
    let name: String = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(person).fetch_one(db).await?;
    Ok(Covered { person, version, renew_months, signed_as, at_door, before, says: format!("{title} for {name}"), title })
}

/// A link as it is kept. Its code is only ever kept hashed.
pub(crate) struct Made<'a> {
    pub id: Uuid,
    pub token_hash: String,
    pub signer: Uuid,
    pub actor: &'a Value,
    pub handed: &'a str,
    pub sent_to: Option<&'a str>,
    pub expires_at: DateTime<Utc>,
    pub asks_code: bool,
}

pub(crate) async fn keep(tx: &mut PgConnection, made: &Made<'_>, papers: &[Covered], club: Uuid) -> Result<()> {
    sqlx::query("INSERT INTO documents.sign_link (id, token_hash, signer_person_id, made_by, handed, sent_to, expires_at, asks_code) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(made.id)
        .bind(&made.token_hash)
        .bind(made.signer)
        .bind(made.actor)
        .bind(made.handed)
        .bind(made.sent_to)
        .bind(made.expires_at)
        .bind(made.asks_code)
        .execute(&mut *tx)
        .await?;
    for p in papers {
        sqlx::query(
            "INSERT INTO documents.link_item (link_id, person_id, template_version_id, signed_as, club_id, renew_months) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(made.id)
        .bind(p.person)
        .bind(p.version)
        .bind(p.signed_as)
        .bind(club)
        .bind(p.renew_months)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Make a link for everything a person, or whoever signs for them, still has to sign.
#[utoipa::path(post, path = "/v1/people/{id}/sign-links", operation_id = "makeSignLink", tag = "Documents", params(("id" = Uuid, Path)), request_body = NewSignLink,
    responses((status = 201, body = SigningLink), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn make_link(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewSignLink>) -> Result<Answer> {
    let clubs = caller.clubs("documents.write")?;
    let Json(body) = body?;
    let address = body.address.trim().trim_end_matches('/');
    if !(address.starts_with("https://") || address.starts_with("http://")) || address.len() > 300 || address.contains(char::is_whitespace) {
        return Err(Error::invalid("address", "Send Harbor's own address."));
    }
    // Harbor knows better where it is, when it was told.
    let address = app.address.as_deref().unwrap_or(address);
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/sign-links"));
    let tx = &mut change.tx;
    // Whoever stands at a desk can sign there for this club, though their record belongs to another.
    let id = if body.at_desk && caller.clubs("desk.use").is_ok() { access::at_desk(tx, &caller, id).await? } else { people::known_at(tx, id, &clubs).await? };
    let club = club_for(tx, &caller, "documents.write", body.club_id, id).await?.ok_or_else(|| Error::invalid("club_id", "Choose a club."))?;
    let club = Club::read(tx, club).await?;
    let today = club.today();
    if let Some(signer) = body.signer_person_id {
        people::seen(tx, &caller, "documents.write", signer).await.map_err(people::no_such("signer_person_id"))?;
    }
    let alone = signs_alone(tx, id).await?;
    let signer = match (body.signer_person_id, alone) {
        (Some(s), _) if s != id => s,
        (_, Some(true)) => id,
        _ => match signers(tx, id, today).await?.first() {
            Some(guardian) if body.signer_person_id.is_none() => *guardian,
            _ => {
                settled(alone)?;
                return Err(Error::conflict("They are a child. Add a guardian who can sign for them first."));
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
    let club_rule = rule(tx, club.id).await?;
    if handed == "email" {
        app.may_send()?;
    }
    if handed == "by_hand" && !club_rule.links_by_hand {
        return Err(Error::conflict("This club lets Harbor send every link. Send it by email, or let them sign at the desk."));
    }
    let mut papers = Vec::new();
    let (mut unproven, mut left_out) = (false, false);
    let open = match body.before {
        Some(class) => covers_class(tx, signer, id, &club, class).await?,
        None => covers(tx, signer, id, &club).await?,
    };
    for p in open {
        if proof_missing(tx, club_rule.needs_proof, p.signed_as, signer, p.person, today).await? {
            // Whoever the link is asked for is never left out of it without a word.
            unproven = true;
            left_out |= p.person == id;
        } else {
            papers.push(p);
        }
    }
    if left_out || (papers.is_empty() && unproven) {
        return Err(Error::invalid("proof", "This club requires proof that a guardian can sign. First record how you know they can sign for this child."));
    }
    if papers.is_empty() {
        return Err(Error::conflict("There is nothing for them to sign."));
    }
    let (link, token, actor) = (Uuid::now_v7(), auth::secret(), caller.actor());
    let expires_at = Utc::now() + if body.at_desk { Duration::hours(1) } else { Duration::days(7) };
    // A link that Harbor sends leads to Harbor's own address, whatever a program asked for.
    let own = if handed == "email" { prepare::setup(tx).await?.address } else { Some(address.to_string()) };
    let address = own.ok_or_else(|| Error::conflict("Harbor does not know its own address yet. Add it under Messages, Setup."))?;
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
    let made = Made {
        id: link,
        token_hash: auth::hash(&token),
        signer,
        actor: &actor,
        handed,
        sent_to: sent_to.as_deref(),
        expires_at,
        // At the desk staff see who signs.
        asks_code: club_rule.asks_code && handed != "desk",
    };
    keep(tx, &made, &papers, club.id).await?;
    let sent = sent_to.is_some();
    let action = if sent { "document.sent" } else { "sign_link.made" };
    audit(
        tx,
        &actor,
        action,
        ("sign_link", link),
        Some(id),
        None,
        Some(json!({ "count": says.len(), "handed": handed, "with_id": signer, "club_id": club.id })),
    )
    .await?;
    event(tx, &actor, "sign_link.made", ("sign_link", link), 1, json!({ "person_id": id, "signer_id": signer, "handed": handed })).await?;
    let made = SigningLink { url: (!sent).then_some(Secret(url)), signer_person_id: signer, signer: name, papers: says, expires_at, sent };
    let answer = change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await?;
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
    if e.kind == "document.runs_out_soon" {
        return runs_out(db, e).await;
    }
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
    let link = mailed(db, b.signer_person_id, &b.made_by, to, if copy { "copy" } else { "sign" }, Some(e.subject_id), until, b.club_id).await?;
    if let Some((link, _)) = link.as_ref().filter(|_| !copy) {
        sqlx::query(
            "INSERT INTO documents.link_item (link_id, person_id, template_version_id, signed_as, club_id, renew_months)
             SELECT $1, person_id, template_version_id, signed_as, club_id, renew_months FROM documents.link_item WHERE link_id = $2 AND document_id IS NULL",
        )
        .bind(link)
        .bind(e.subject_id)
        .execute(&mut *db)
        .await?;
    }
    let url = link.map(|l| l.1);
    Ok(Some(letter(b.signer_person_id, b.people[0], &whom, &b.papers, &club, until, url)))
}

/// A link that goes in a message. Without an address to write to, or one that Harbor is reached at, there is none.
#[allow(clippy::too_many_arguments)]
async fn mailed(
    db: &mut PgConnection,
    signer: Uuid,
    made_by: &Value,
    to: Option<String>,
    purpose: &str,
    after: Option<Uuid>,
    until: DateTime<Utc>,
    club: Uuid,
) -> Result<Option<(Uuid, String)>> {
    let (Some(to), Some(address)) = (to, prepare::setup(&mut *db).await?.address) else { return Ok(None) };
    let (link, token) = (Uuid::now_v7(), auth::secret());
    sqlx::query("INSERT INTO documents.sign_link (id, token_hash, signer_person_id, made_by, handed, sent_to, purpose, after_link, expires_at, asks_code) VALUES ($1, $2, $3, $4, 'email', $5, $6, $7, $8, $9)")
        .bind(link)
        .bind(auth::hash(&token))
        .bind(signer)
        .bind(made_by)
        .bind(to)
        .bind(purpose)
        .bind(after)
        .bind(until)
        .bind(rule(&mut *db, club).await?.asks_code)
        .execute(db)
        .await?;
    Ok(Some((link, format!("{address}/sign#{token}"))))
}

/// Papers that run out on one day, with a link to sign them again before it. Nothing when they were signed meanwhile.
async fn runs_out(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let day = e.data["runs_out_on"].as_str().and_then(|d| d.parse::<NaiveDate>().ok());
    let (Some(person), Some(club), Some(day)) = (e.id_in("person_id"), e.id_in("club_id"), day) else { return Ok(None) };
    let club = Club::read(&mut *db, club).await?;
    let (today, by) = (club.today(), e.data["signer"].as_str().unwrap_or("self"));
    let signer: Option<Uuid> = if by == "payer" {
        sqlx::query_scalar(
            "SELECT a.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account a ON a.id = m.account_id
             WHERE mp.person_id = $1 AND m.state <> 'ended' ORDER BY (m.club_id = $2) DESC, m.starts_on LIMIT 1",
        )
        .bind(person)
        .bind(club.id)
        .fetch_optional(&mut *db)
        .await?
        .flatten()
    } else {
        Some(messages::reader(&mut *db, person, "email", Some(&club)).await?.0)
    };
    let Some(signer) = signer else { return Ok(None) };
    let mut papers = Vec::new();
    for n in documents::running_out(&mut *db, &club, &[person], today, day).await?.remove(&person).unwrap_or_default() {
        if n.signer == by
            && let Some(signed_as) = standing(&mut *db, signer, person, by, today).await?
        {
            papers.push((n, signed_as));
        }
    }
    if papers.is_empty() {
        return Ok(None);
    }
    let name: String = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *db).await?;
    let says: Vec<String> = papers.iter().map(|(n, _)| format!("{} for {name}", n.title)).collect();
    let until = Utc::now() + Duration::days((day - today).num_days() + 7);
    let (_, to) = messages::reader(&mut *db, signer, "email", Some(&club)).await?;
    let made_by = json!({ "kind": "harbor", "name": "Harbor" });
    let link = mailed(db, signer, &made_by, to, "sign", None, until, club.id).await?;
    for (n, signed_as) in papers.iter().filter(|_| link.is_some()) {
        sqlx::query(
            "INSERT INTO documents.link_item (link_id, person_id, template_version_id, signed_as, club_id, renew_months) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(link.as_ref().map(|l| l.0))
        .bind(person)
        .bind(n.template_version_id)
        .bind(signed_as)
        .bind(club.id)
        .bind(n.renew_months)
        .execute(&mut *db)
        .await?;
    }
    let whom = names_of(&mut *db, [person].into_iter()).await?;
    let mut f = letter(signer, person, &whom, &says, &club, until, link.map(|l| l.1));
    f.say("runs_out", documents::long(day));
    Ok(Some(f))
}

/// What a club chose about links to sign.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SigningRule {
    pub club_id: Uuid,
    /// Staff may copy a link and pass it on. Otherwise Harbor sends it, or it is signed at the desk.
    pub links_by_hand: bool,
    /// A link shows nothing until a code sent to the signer is typed in as well.
    pub asks_code: bool,
    /// Nobody signs for a child before staff wrote down how they know that they may.
    pub needs_proof: bool,
    /// What is read before the first signature. Empty is the text that comes with Harbor.
    pub electronic: Option<String>,
    /// Until this day a missing paper only reminds and stops nobody, for a club that has just moved in.
    pub lets_in_until: Option<NaiveDate>,
    pub version: i32,
}
const RULE: &str = "club_id, links_by_hand, asks_code, needs_proof, electronic, lets_in_until, version";

pub async fn rule(db: &mut PgConnection, club: Uuid) -> Result<SigningRule> {
    let own = sqlx::query_as(crate::db::fixed(format!("SELECT {RULE} FROM documents.club_rule WHERE club_id = $1"))).bind(club).fetch_optional(db).await?;
    Ok(own.unwrap_or(SigningRule {
        club_id: club,
        links_by_hand: true,
        asks_code: false,
        needs_proof: false,
        electronic: None,
        lets_in_until: None,
        version: 0,
    }))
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
pub async fn save_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SigningRule>) -> Result<Answer> {
    caller.need_any(&["settings.manage"])?;
    let Json(body) = body?;
    caller.need_at("settings.manage", body.club_id)?;
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/document-rules");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let before = rule(tx, body.club_id).await?;
    if body.asks_code && !before.asks_code {
        let sends: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM messages.club_rule WHERE club_id = $1 AND sends_from <= now())")
            .bind(body.club_id)
            .fetch_one(&mut **tx)
            .await?;
        if !sends {
            return Err(Error::conflict("This club does not send messages yet, so no code would arrive. Switch it on under Messages, Setup."));
        }
    }
    let electronic = body.electronic.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if electronic.is_some_and(|t| !(40..=4_000).contains(&t.chars().count())) {
        return Err(Error::invalid("electronic", "Explain in a few sentences what they agree to, and that they can use paper instead."));
    }
    let saved: Option<SigningRule> = sqlx::query_as(crate::db::fixed(format!(
        "INSERT INTO documents.club_rule (club_id, links_by_hand, asks_code, needs_proof, electronic, lets_in_until)
           SELECT $1, $2, $4, $5, $6, $7 WHERE $3 = 0 OR EXISTS (SELECT 1 FROM documents.club_rule WHERE club_id = $1)
         ON CONFLICT (club_id) DO UPDATE SET links_by_hand = excluded.links_by_hand, asks_code = excluded.asks_code, needs_proof = excluded.needs_proof, electronic = excluded.electronic,
             lets_in_until = excluded.lets_in_until, version = documents.club_rule.version + 1, updated_at = now()
           WHERE documents.club_rule.version = $3 RETURNING {RULE}"
    )))
    .bind(body.club_id)
    .bind(body.links_by_hand)
    .bind(body.version)
    .bind(body.asks_code)
    .bind(body.needs_proof)
    .bind(electronic)
    .bind(body.lets_in_until)
    .fetch_optional(&mut **tx)
    .await?;
    let saved = saved.ok_or_else(Error::stale)?;
    let actor = caller.actor();
    audit(tx, &actor, "signing_rule.set", ("club", body.club_id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&saved)?)).await?;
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
    /// Since this day the club uses a newer text for whoever is asked now. This page keeps the one it was made for.
    pub newer_since: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct SignPage {
    pub club: String,
    pub signer: String,
    /// Signed at the desk, so the page belongs to the club's screen.
    pub at_desk: bool,
    pub finished: bool,
    /// A code has to be typed in first. Until then nothing else is said here, not even whose papers they are.
    pub asks_code: bool,
    /// Where the code went, with most of it hidden. Empty before it is asked for.
    pub code_sent_to: Option<String>,
    /// What to agree to before the first signature. Empty once that is done.
    pub electronic: Option<String>,
    pub papers: Vec<PaperToSign>,
}

/// Send it back in `X-Harbor-Pass` with everything that follows.
#[derive(Serialize, ToSchema)]
pub struct SignPass {
    /// Shown once, to the browser that typed the code in.
    pub pass: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SignCode {
    pub code: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ElectronicYes {
    pub agreed: bool,
    /// The words that were read, as the page gave them.
    pub text: String,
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
    purpose: String,
    asks_code: bool,
    /// The code was typed in, in this browser.
    proven: bool,
    code_sent_to: Option<String>,
    electronic_at: Option<DateTime<Utc>>,
    electronic: Option<String>,
}
impl LinkRow {
    /// How it reached whoever signed, as the paper says it.
    fn how(&self) -> String {
        let by = self.made_by["name"].as_str().unwrap_or("staff");
        match (self.handed.as_str(), &self.sent_to) {
            _ if self.made_by["kind"] == "member" => format!("From their own account, after {by} signed in there"),
            ("desk", _) => format!("On a screen at the desk, with {by}"),
            ("email", Some(to)) => format!("With a link that Harbor sent to {to}, asked for by {by}"),
            _ => format!("With a link that {by} shared. Harbor did not send it and cannot confirm who received it"),
        }
    }
}

async fn find_link(app: &App, db: &mut PgConnection, link: &SignLink) -> Result<LinkRow> {
    let row = sqlx::query_as(
        "UPDATE documents.sign_link SET opened_at = coalesce(opened_at, now()) WHERE token_hash = $1 AND expires_at > now() AND ended_at IS NULL
         RETURNING id, CASE purpose WHEN 'copy' THEN after_link ELSE id END AS shows, signer_person_id, handed, sent_to, made_by, purpose, asks_code, coalesce(pass_hash = $2, false) AS proven, code_sent_to, electronic_at, electronic",
    )
    .bind(&link.token)
    .bind(&link.pass)
    .fetch_optional(db)
    .await?;
    match row {
        Some(row) => Ok(row),
        None => {
            limits::count(&app.pool, None, &GUESSES, &link.from).await?;
            Err(no_link())
        }
    }
}

/// The link, once it is known who holds it.
async fn proven_link(app: &App, db: &mut PgConnection, link: &SignLink) -> Result<LinkRow> {
    let row = find_link(app, db, link).await?;
    if row.asks_code && !row.proven {
        return Err(Error::Told(Box::new(Problem {
            kind: "code_needed".into(),
            status: 401,
            detail: "First enter the code that was sent to you.".into(),
            field: None,
            blocked_by: None,
        })));
    }
    Ok(row)
}

/// Enough of an address to know it by, and no more.
fn masked(address: &str) -> String {
    let start: String = address.chars().take(2).collect();
    match address.rsplit_once('@') {
        Some((_, domain)) => format!("{start}...@{domain}"),
        None => format!("...{}", address.chars().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect::<String>()),
    }
}

/// The club whose papers a link shows.
async fn club_of(db: &mut PgConnection, link: &LinkRow) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT club_id FROM documents.link_item WHERE link_id = $1 AND club_id IS NOT NULL LIMIT 1")
        .bind(link.shows)
        .fetch_optional(db)
        .await?)
}

/// Who a paper asks for, from how it is signed.
fn asked_of(signed_as: &str) -> &'static str {
    if signed_as == "payer" { "payer" } else { "self" }
}

async fn page(db: &mut PgConnection, link: &LinkRow) -> Result<SignPage> {
    let first = club_of(&mut *db, link).await?;
    if link.asks_code && !link.proven {
        let club = match first {
            Some(id) => Club::read(&mut *db, id).await?.name,
            None => String::new(),
        };
        let code_sent_to = link.code_sent_to.as_deref().map(masked);
        return Ok(SignPage { club, signer: String::new(), at_desk: false, finished: false, asks_code: true, code_sent_to, electronic: None, papers: vec![] });
    }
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
        /// What was signed, when it was. It is shown as it was then, whatever is true by now.
        was: Option<String>,
        was_title: Option<String>,
        newer_since: Option<NaiveDate>,
    }
    let items: Vec<Item> = sqlx::query_as(
        "SELECT i.person_id, i.template_version_id, i.signed_as, i.club_id, i.document_id, v.title, v.body, v.questions, p.first_name || ' ' || p.last_name AS person, p.birth_date, d.body AS was, d.title AS was_title,
           (SELECT coalesce(n.starts_on, (SELECT platform.local(n.published_at, c.zone_moments, c.zone_offsets)::date FROM platform.club c WHERE c.id = i.club_id), (n.published_at AT TIME ZONE 'UTC')::date) FROM documents.template_version n
             WHERE i.document_id IS NULL AND n.id = documents.live_version(v.template_id, platform.today(i.club_id)) AND n.number > v.number) AS newer_since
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
        let today = day(&mut *db, club.as_ref()).await?;
        // Whoever may no longer sign for somebody no longer reads their papers either, signed or not.
        if standing(&mut *db, link.signer_person_id, i.person_id, asked_of(&i.signed_as), today).await? != Some(i.signed_as.as_str()) {
            continue;
        }
        let values = values(&mut *db, i.person_id, Some(link.signer_person_id), None, club.as_ref()).await?;
        let (title, body) = (i.was_title.unwrap_or_else(|| fill(&i.title, &values)), i.was.unwrap_or_else(|| fill(&i.body, &values)));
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
            newer_since: i.newer_since,
        });
        at = at.or(club.map(|c| c.name));
    }
    if papers.is_empty() {
        return Err(no_link());
    }
    let signer =
        sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(link.signer_person_id).fetch_one(&mut *db).await?;
    let finished = papers.iter().all(|p| p.document_id.is_some());
    let electronic = if finished || link.purpose == "copy" || link.electronic_at.is_some() { None } else { Some(electronic(db, first).await?) };
    Ok(SignPage { club: at.unwrap_or_default(), signer, at_desk: link.handed == "desk", finished, asks_code: false, code_sent_to: None, electronic, papers })
}

async fn electronic(db: &mut PgConnection, club: Option<Uuid>) -> Result<String> {
    let own = match club {
        Some(club) => rule(db, club).await?.electronic,
        None => None,
    };
    Ok(own.unwrap_or_else(|| ELECTRONIC.into()))
}

/// What a signing link asks for. The code from the link goes in `X-Harbor-Link`.
#[utoipa::path(get, path = "/v1/sign", operation_id = "openSignLink", tag = "Signing", params(("X-Harbor-Link" = String, Header), ("X-Harbor-Pass" = Option<String>, Header, description = "Where the club asks for a code")),
    responses((status = 200, body = SignPage), (status = 401, body = Problem)))]
pub async fn open(State(app): State<App>, link: SignLink) -> Result<Json<SignPage>> {
    let mut db = app.pool.acquire().await?;
    let row = find_link(&app, &mut db, &link).await?;
    Ok(Json(page(&mut db, &row).await?))
}

/// Send the signer a code for this link. A newer code takes the place of the one before.
#[utoipa::path(post, path = "/v1/sign/code", operation_id = "sendSignCode", tag = "Signing", params(("X-Harbor-Link" = String, Header)),
    responses((status = 200, body = SignPage), (status = 401, body = Problem), (status = 409, body = Problem), (status = 429, body = Problem)))]
pub async fn send_code(State(app): State<App>, link: SignLink) -> Result<Json<SignPage>> {
    let mut tx = app.pool.begin().await?;
    let mut row = find_link(&app, &mut tx, &link).await?;
    if !row.asks_code {
        return Err(Error::conflict("This link asks for no code."));
    }
    app.may_send()?;
    limits::count(&app.pool, None, &CODES, &link.token).await?;
    let code = format!("{:06}", rand::random_range(0..1_000_000u32));
    let mut facts = Facts::new(club_of(&mut tx, &row).await?, To::Person(row.signer_person_id), None);
    facts.say("code", format!("{} {}", &code[..3], &code[3..]));
    facts.say("minutes", MINUTES.to_string());
    let to = write_now(&mut tx, "sign_code", &facts).await?;
    sqlx::query(
        "UPDATE documents.sign_link SET code_hash = $2, code_until = now() + make_interval(mins => $3), code_tries = 0, code_sent_to = $4 WHERE id = $1",
    )
    .bind(row.id)
    .bind(auth::hash(&format!("{}{code}", row.id)))
    .bind(MINUTES as i32)
    .bind(&to)
    .execute(&mut *tx)
    .await?;
    row.code_sent_to = Some(to);
    let page = page(&mut tx, &row).await?;
    tx.commit().await?;
    app.start(crate::app::Job::Send).await?;
    Ok(Json(page))
}

/// Type the code in. Five tries for each code. The answer opens the papers for this browser only.
#[utoipa::path(post, path = "/v1/sign/code/check", operation_id = "checkSignCode", tag = "Signing", params(("X-Harbor-Link" = String, Header)), request_body = SignCode,
    responses((status = 200, body = SignPass), (status = 401, body = Problem), (status = 422, body = Problem)))]
pub async fn check_code(State(app): State<App>, link: SignLink, Json(body): Json<SignCode>) -> Result<Json<SignPass>> {
    let mut tx = app.pool.begin().await?;
    let row = find_link(&app, &mut tx, &link).await?;
    let code: String = body.code.chars().filter(char::is_ascii_digit).collect();
    let pass = auth::secret();
    // One statement: two tries at the same time are two tries.
    let right: Option<(bool,)> = sqlx::query_as(
        "UPDATE documents.sign_link SET code_tries = code_tries + 1, pass_hash = CASE WHEN code_hash = $2 THEN $3 ELSE pass_hash END, code_until = CASE WHEN code_hash = $2 THEN now() ELSE code_until END
         WHERE id = $1 AND code_hash IS NOT NULL AND code_until > now() AND code_tries < $4 RETURNING code_hash = $2",
    )
    .bind(row.id)
    .bind(auth::hash(&format!("{}{code}", row.id)))
    .bind(auth::hash(&pass))
    .bind(TRIES)
    .fetch_optional(&mut *tx)
    .await?;
    if !matches!(right, Some((true,))) {
        let outside = json!({ "kind": "outside", "name": "Anyone with the link" });
        looked(&mut tx, &outside, "sign_code.refused", ("sign_link", row.id), row.signer_person_id, json!({})).await?;
    }
    tx.commit().await?;
    match right {
        Some((true,)) => Ok(Json(SignPass { pass })),
        Some((false,)) => Err(Error::invalid("code", "That code doesn't match. Use the code in the newest message.")),
        None => Err(Error::invalid("code", "This code no longer works. Ask for a new one.")),
    }
}

/// Agree to sign on a screen instead of on paper. Nothing can be signed before.
#[utoipa::path(post, path = "/v1/sign/electronic", operation_id = "agreeToSignElectronically", tag = "Signing", params(("X-Harbor-Link" = String, Header), ("X-Harbor-Pass" = Option<String>, Header, description = "Where the club asks for a code")), request_body = ElectronicYes,
    responses((status = 200, body = SignPage), (status = 401, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn agree(State(app): State<App>, link: SignLink, Json(body): Json<ElectronicYes>) -> Result<Json<SignPage>> {
    let mut tx = app.pool.begin().await?;
    let mut row = proven_link(&app, &mut tx, &link).await?;
    if !body.agreed {
        return Err(Error::invalid("agreed", "Agree to sign on this screen, or ask the club to sign on paper."));
    }
    if row.electronic_at.is_none() {
        let club = club_of(&mut tx, &row).await?;
        if electronic(&mut tx, club).await? != body.text {
            return Err(Error::conflict("This text has changed since you opened it. Please read it again."));
        }
        let at: DateTime<Utc> = sqlx::query_scalar("UPDATE documents.sign_link SET electronic_at = coalesce(electronic_at, now()), electronic = coalesce(electronic, $2) WHERE id = $1 RETURNING electronic_at")
            .bind(row.id)
            .bind(&body.text)
            .fetch_one(&mut *tx)
            .await?;
        row.electronic_at = Some(at);
    }
    let page = page(&mut tx, &row).await?;
    tx.commit().await?;
    Ok(Json(page))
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
    /// Signing for a child, they said that they are its parent or guardian.
    #[serde(default)]
    pub may_sign: bool,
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

/// Where the signature came from. The device is what the browser says of itself, and kept short.
fn came_from(address: &Address, headers: &HeaderMap) -> Value {
    let device = headers.get("user-agent").and_then(|v| v.to_str().ok()).map(|v| v.chars().take(300).collect::<String>());
    json!({ "address": address.known(), "device": device })
}

/// Until when the storage itself refuses to give a signed file up: as long as the kind is kept, from today.
async fn locked_until(db: &mut PgConnection, version: Uuid, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let years: i32 = sqlx::query_scalar(
        "SELECT k.years FROM documents.template_version v JOIN documents.template t ON t.id = v.template_id JOIN documents.keep_rule k ON k.kind = t.kind WHERE v.id = $1",
    )
    .bind(version)
    .fetch_one(db)
    .await?;
    Ok(now.checked_add_months(Months::new(12 * years.unsigned_abs())).unwrap_or(now))
}

/// Sign one paper of a link. The same paper is signed once, however often this is sent.
#[utoipa::path(post, path = "/v1/sign", operation_id = "signPaper", tag = "Signing", params(("X-Harbor-Link" = String, Header), ("X-Harbor-Pass" = Option<String>, Header, description = "Where the club asks for a code")), request_body = Signature,
    responses((status = 200, body = SignPage), (status = 401, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn sign(State(app): State<App>, link: SignLink, address: Address, headers: HeaderMap, Json(body): Json<Signature>) -> Result<Json<SignPage>> {
    let name = body.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.chars().count() < 2 || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Enter your full name."));
    }
    if !body.agreed {
        return Err(Error::invalid("agreed", "Please confirm that you have read this and agree."));
    }
    let points: usize = body.drawn.iter().flatten().map(Vec::len).sum();
    if body.drawn.is_some() && !(2..=20_000).contains(&points) {
        return Err(Error::invalid("drawn", "Draw your signature again, or type it."));
    }
    let mut tx = app.pool.begin().await?;
    let link = proven_link(&app, &mut tx, &link).await?;
    // Two links for the same paper, open at once on two phones, are one after the other from here on.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(crate::db::lock_key(&format!("sign {} {} {}", link.signer_person_id, body.person_id, body.template_version_id)))
        .execute(&mut *tx)
        .await?;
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
    let Some(electronic_at) = link.electronic_at else {
        return Err(Error::invalid("electronic", "First agree to sign on this screen."));
    };
    if item.signed_as == "guardian" && !body.may_sign {
        return Err(Error::invalid("may_sign", "Please confirm that you are the parent or guardian."));
    }
    let club = match item.club_id {
        Some(id) => Some(Club::read(&mut tx, id).await?),
        None => None,
    };
    let today = day(&mut tx, club.as_ref()).await?;
    if let Some(club) = &club {
        let needs_proof = rule(&mut tx, club.id).await?.needs_proof;
        if proof_missing(&mut tx, needs_proof, &item.signed_as, link.signer_person_id, body.person_id, today).await? {
            return Err(Error::conflict("The club has to confirm first that you can sign for them. Please ask at the front desk."));
        }
    }
    // The right to sign may have ended since the link was made.
    if standing(&mut tx, link.signer_person_id, body.person_id, asked_of(&item.signed_as), today).await? != Some(item.signed_as.as_str()) {
        return Err(Error::conflict("You can no longer sign this for them. Please contact the club."));
    }
    let now_reads = page(&mut tx, &link).await?;
    let paper = now_reads
        .papers
        .into_iter()
        .find(|p| p.person_id == body.person_id && p.template_version_id == body.template_version_id)
        .ok_or_else(|| Error::not_found("paper"))?;
    if paper.text_sha256 != body.text_sha256 {
        return Err(Error::conflict("Something in this paper has changed since you opened it. Please read it again."));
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
    let from = came_from(&address, &headers);
    let there = club.as_ref().map_or_else(String::new, |c| format!("{} at the club, ", c.clock(now).format("%B %-d, %Y %H:%M")));
    let relation = match item.signed_as.as_str() {
        "guardian" => format!("{}. They said that they are the parent or guardian", paper.person),
        "payer" => format!("{}, as the person who pays", paper.person),
        _ => paper.person.clone(),
    };
    let mut signing = vec![
        ("Signed by".to_string(), name.clone()),
        ("On record as".into(), now_reads.signer.clone()),
        ("For".into(), relation),
        ("When".into(), format!("{there}{} UTC", now.format("%Y-%m-%d %H:%M:%S"))),
        ("How".into(), link.how()),
        ("Without paper".into(), format!("Agreed to on {} UTC", electronic_at.format("%Y-%m-%d %H:%M:%S"))),
    ];
    let proven_by = link.code_sent_to.as_ref().filter(|_| link.asks_code);
    if let Some(to) = proven_by {
        signing.push(("Code".into(), format!("Entered the code that Harbor sent to {to}")));
    }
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
    let until = locked_until(&mut tx, body.template_version_id, now).await?;
    app.files.keep(&key, bytes.clone(), until).await?;
    sqlx::query(
        "INSERT INTO documents.document (id, person_id, club_id, template_version_id, kind, title, body, text_sha256, object_key, file_sha256, size_bytes, signer_person_id, signed_name, drawn,
           signed_as, signed_through, signed_from, witnessed_by, sign_link_id, good_until, created_at, template_id, proven_by, electronic_at, electronic)
         SELECT $1, $2, $3, $4, t.kind, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, t.id, $21, $22, $23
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
    .bind(proven_by)
    .bind(electronic_at)
    .bind(&link.electronic)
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
    // Every link that asks the same signer for this paper has its answer now.
    sqlx::query(
        "UPDATE documents.link_item i SET document_id = $4 FROM documents.sign_link l
         WHERE l.id = i.link_id AND l.signer_person_id = $1 AND i.person_id = $2 AND i.template_version_id = $3 AND i.document_id IS NULL",
    )
    .bind(link.signer_person_id)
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
    // With both fingerprints in the audit log, its seals cover the paper as well.
    let prints = json!({ "title": paper.title, "text_sha256": paper.text_sha256, "file_sha256": hex::encode(Sha256::digest(&bytes)), "signed_as": item.signed_as, "club_id": item.club_id });
    audit(&mut tx, &actor, "document.signed", ("document", id), Some(body.person_id), None, Some(prints)).await?;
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
#[utoipa::path(get, path = "/v1/sign/copies/{id}", operation_id = "readSignedCopy", tag = "Signing", params(("id" = Uuid, Path), ("X-Harbor-Link" = String, Header), ("X-Harbor-Pass" = Option<String>, Header, description = "Where the club asks for a code")),
    responses((status = 200, content_type = "application/pdf", body = Vec<u8>), (status = 401, body = Problem)))]
pub async fn copy(State(app): State<App>, link: SignLink, Path(id): Path<Uuid>) -> Result<Response> {
    let mut db = app.pool.acquire().await?;
    let row = proven_link(&app, &mut db, &link).await?;
    let own: Option<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT person_id, signed_as, club_id FROM documents.link_item WHERE link_id = $1 AND document_id = $2")
            .bind(row.shows)
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    let (person, signed_as, club) = own.ok_or_else(|| Error::not_found("copy"))?;
    let today = crate::db::today(&mut db, club).await?;
    if standing(&mut db, row.signer_person_id, person, asked_of(&signed_as), today).await? != Some(signed_as.as_str()) {
        return Err(Error::not_found("copy"));
    }
    let name: String =
        sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(row.signer_person_id).fetch_one(&mut *db).await?;
    drop(db);
    let (title, bytes) = locked_file(&app, id).await?;
    documents::opened(&app, &json!({ "kind": "person", "id": row.signer_person_id, "name": name }), person, id).await?;
    download(&format!("{title}.pdf"), FILES, bytes)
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
            purpose: "sign".into(),
            asks_code: false,
            proven: false,
            code_sent_to: None,
            electronic_at: None,
            electronic: None,
        };
        assert_eq!(link("email", Some("ada@example.com")).how(), "With a link that Harbor sent to ada@example.com, asked for by Marta Quill");
        assert!(link("by_hand", None).how().starts_with("With a link that Marta Quill shared."));
        assert_eq!(link("desk", None).how(), "On a screen at the desk, with Marta Quill");
    }
}
