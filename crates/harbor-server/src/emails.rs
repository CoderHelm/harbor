//! Staff correcting the email of a member by hand. It gets no other treatment than an email that changes in any
//! other way: the one before is told and can object, what stood on it ends, and money waits for the new one.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::family;
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace};
use crate::people::{self, Profile};
use crate::people_find::looked_after_by;
use crate::unconfirmed::{self, open, others_say, why};

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EmailFields {
    /// Null takes the one before away and puts none in its place.
    #[schema(example = "ada@example.com")]
    pub email: Option<String>,
    /// The id of the contact it takes the place of. Leave out for their main email.
    pub instead_of: Option<Uuid>,
    /// How you know that it is theirs. It stays in the history with your name and the time.
    #[schema(example = "Came to the desk with a passport", max_length = 200)]
    pub how: String,
}

/// A member signs in with one email at every club, and acts with it for everybody they hold rights over. So staff of one
/// club do not change it for the clubs of any of them.
pub(crate) async fn all_agree(db: &mut PgConnection, caller: &Caller, person: Uuid, mine: &Option<Vec<Uuid>>) -> Result<()> {
    let Some(mine) = mine else { return Ok(()) };
    let others: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT c.id, c.name, people.at_clubs($1, ARRAY[c.id]) FROM platform.club c WHERE c.id <> ALL($2)
           AND EXISTS (SELECT 1 FROM unnest(people.acts_for($1) || $1::uuid) who WHERE people.at_clubs(who, ARRAY[c.id])) ORDER BY c.name, c.id",
    )
    .bind(person)
    .bind(mine)
    .fetch_all(db)
    .await?;
    if others.is_empty() {
        return Ok(());
    }
    let seen = caller.clubs("people.read").unwrap_or(Some(Vec::new()));
    let named: Vec<&str> = others.iter().filter(|(id, ..)| seen.as_ref().is_none_or(|s| s.contains(id))).map(|(_, name, _)| name.as_str()).collect();
    let who = match (named.as_slice(), named.len() == others.len()) {
        ([], _) => "another club".to_string(),
        (all, true) => all.join(" and "),
        (all, false) => format!("{} and another club", all.join(", ")),
    };
    let theirs = if others.iter().all(|o| o.2) { "They belong" } else { "They or somebody they act for belong" };
    Err(Error::because(
        403,
        "other_club",
        format!("{theirs} to {who} too, and the same email signs in there. Somebody who looks after members at all of these clubs has to change it."),
    ))
}

/// Writes down who decided that these emails are theirs. Whoever ends one of them at this moment is waited for, since what
/// was decided ends with it.
pub(crate) async fn keep(db: &mut PgConnection, person: Uuid, emails: &[String], by: &Value) -> Result<()> {
    sqlx::query(
        "WITH live AS (SELECT lower(value) AS email FROM people.person_contact
           WHERE person_id = $1 AND kind = 'email' AND ended_at IS NULL AND lower(value) = ANY(SELECT lower(e) FROM unnest($2::text[]) e) ORDER BY id FOR SHARE)
         INSERT INTO people.email_decision (person_id, email, decided_by) SELECT DISTINCT $1::uuid, email, $3::jsonb FROM live
         ON CONFLICT (person_id, email) DO NOTHING",
    )
    .bind(person)
    .bind(emails)
    .bind(by)
    .execute(db)
    .await?;
    Ok(())
}

/// The emails nobody at the club has decided about. Holds their record, so that no other one arrives before this is over.
pub(crate) async fn undecided(db: &mut PgConnection, person: Uuid) -> Result<Vec<String>> {
    people::lock(db, &[person]).await?;
    Ok(sqlx::query_scalar("SELECT people.undecided_emails($1)").bind(person).fetch_one(db).await?)
}

/// Decides that these emails are theirs, for whoever looks after them everywhere.
pub(crate) async fn decide(db: &mut PgConnection, caller: &Caller, person: Uuid, mine: &Option<Vec<Uuid>>, emails: &[String], how: &str) -> Result<()> {
    if emails.is_empty() {
        return Ok(());
    }
    all_agree(db, caller, person, mine).await?;
    let actor = caller.actor();
    keep(db, person, emails, &actor).await?;
    let says = format!("{} {} theirs.", emails.join(" and "), if emails.len() == 1 { "is" } else { "are" });
    let after = json!({ "title": "Email confirmed", "says": says, "reason": how, "email": emails.join(", ") });
    audit(db, &actor, "person.email_decided", ("person", person), Some(person), None, Some(after)).await
}

/// Whoever reads an email of somebody acts for everybody they hold rights over. So before they get a right, a person has
/// seen every email that nobody decided about, and sends them along.
pub(crate) async fn seen(db: &mut PgConnection, caller: &Caller, person: Uuid, mine: &Option<Vec<Uuid>>, emails: &[String]) -> Result<()> {
    let open = shown(db, person, emails).await?;
    decide(db, caller, person, mine, &open, "Confirmed when rights were given").await
}

/// The emails nobody has decided about, when all of them are among those that were sent.
pub(crate) async fn shown(db: &mut PgConnection, person: Uuid, emails: &[String]) -> Result<Vec<String>> {
    let open = undecided(db, person).await?;
    let sent: Vec<String> = emails.iter().map(|e| e.trim().to_lowercase()).collect();
    if open.iter().any(|e| !sent.contains(e)) {
        let name: String =
            sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *db).await?;
        let (belong, it) = if open.len() == 1 { ("belongs", "it") } else { ("belong", "them") };
        let detail = format!(
            "Nobody has decided yet that {} {belong} to {name}. Whoever reads {it} can use these rights, so look at {it} first and confirm {it}.",
            open.join(" and ")
        );
        return Err(Error::because(409, "email_undecided", detail));
    }
    Ok(open)
}

/// Correct a member's email. Whoever has the email before is told and can say that it was not them. Sign-ins that stood on
/// it end, and money online waits until somebody signs in with the new one. Sending the one that is there changes nothing but
/// says that it is theirs, which it needs before they act for somebody with it. A person who
/// signed in within the last ten minutes does this, and only one who looks after members at every club that knows this one or anybody they hold rights over.
#[utoipa::path(put, path = "/v1/people/{id}/email", operation_id = "changeEmail", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = EmailFields,
    responses((status = 200, body = Profile), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<EmailFields>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let how = explained(&body.how)?;
    let email = body.email.as_deref().map(str::trim).filter(|e| !e.is_empty());
    let email = email.map(|e| harbor_core::check::email(e).ok_or_else(|| Error::invalid("email", "This is not an email address."))).transpose()?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/people/{id}/email {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &mine).await?;
    let person = people::profile(tx, id, true).await?;
    all_agree(tx, &caller, id, &mine).await?;
    if person.version != expected {
        return Err(Error::stale());
    }
    let all: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT id, value, is_primary FROM people.person_contact WHERE person_id = $1 AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id FOR UPDATE",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    let old = match body.instead_of {
        Some(contact) => Some(all.iter().find(|c| c.0 == contact).ok_or_else(|| Error::invalid("instead_of", "They do not have this email any more."))?),
        None => all.first(),
    };
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    match (&email, old) {
        (None, None) => return Err(Error::invalid("email", "They have no email. Write one.")),
        (Some(new), Some(old)) if same(new, &old.1) => {
            let open: Vec<String> = undecided(tx, id).await?.into_iter().filter(|e| same(e, new)).collect();
            decide(tx, &caller, id, &mine, &open, how).await?;
            return change.finish(&app, Answer::new(StatusCode::OK, person.version, &person)?).await;
        }
        (Some(new), _) if all.iter().any(|c| same(new, &c.1)) => return Err(Error::conflict("They have this email already.")),
        _ => {}
    }
    if let Some(old) = old {
        sqlx::query("UPDATE people.person_contact SET ended_at = now(), is_primary = false, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(old.0)
            .execute(&mut **tx)
            .await?;
    }
    if let Some(new) = &email {
        sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'email', $3, $4)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(new)
            .bind(old.is_none_or(|o| o.2))
            .execute(&mut **tx)
            .await?;
        keep(tx, id, std::slice::from_ref(new), &caller.actor()).await?;
    }
    sqlx::query("UPDATE people.person SET version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let (after, actor) = (people::profile(tx, id, false).await?, caller.actor());
    let was = old.map(|o| json!({ "email": o.1 }));
    audit(tx, &actor, "person.email_changed", ("person", id), Some(id), was, Some(json!({ "email": email, "reason": how }))).await?;
    event(tx, &actor, "person.updated", ("person", id), after.version, json!({ "changed": ["email"] })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

// --------------------------------------------------------- those nobody decided about

/// Rights over somebody that nobody at the club has confirmed.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct RightToConfirm {
    pub id: Uuid,
    /// Send it along when you confirm, so that nobody confirms more than was on the screen.
    pub version: i32,
    /// Whom the rights are over.
    pub person_id: Uuid,
    #[schema(example = "Ben Moss")]
    pub name: String,
    pub rights: Vec<String>,
    pub ends_on: Option<NaiveDate>,
    /// What stands in the way of confirming it as it is: `email`, `child` or `club`, as in `pageRightsToConfirm`. Null when nothing does.
    pub why: Option<String>,
}

/// An email that several people have.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct SharedEmail {
    #[schema(example = "family@example.com")]
    pub email: String,
    /// How many people whom your clubs know have it, with this one.
    pub people: i64,
}

/// Somebody with something that nobody at the club has decided about: an email, when they act or pay for others, or a right.
#[derive(Serialize, FromRow, ToSchema)]
pub struct EmailToConfirm {
    /// Who it is.
    pub id: Uuid,
    #[schema(example = "Ada Moss")]
    pub name: String,
    pub birth_date: Option<NaiveDate>,
    /// Where they are at home.
    pub club: Option<String>,
    /// Their first email.
    pub email: Option<String>,
    /// Emails of theirs that nobody has decided about.
    pub emails: Vec<String>,
    /// Those of their emails that others have too. Whoever reads such an email can sign in as any of them.
    #[schema(value_type = Vec<SharedEmail>)]
    pub shared: sqlx::types::Json<Vec<SharedEmail>>,
    /// Rights they hold that nobody confirmed, over people whom your clubs know.
    #[schema(value_type = Vec<RightToConfirm>)]
    pub rights: sqlx::types::Json<Vec<RightToConfirm>>,
    /// All that they may do for others once everything is confirmed.
    #[schema(example = json!(["view", "sign_for"]))]
    pub may: Vec<String>,
    /// Whom they hold rights over, now or from a later day, as far as your clubs know them.
    #[schema(example = json!(["Ben Moss"]))]
    pub acts_for: Vec<String>,
    /// Others on the memberships they pay for, as far as your clubs know them.
    pub pays_for: Vec<String>,
    /// A key, a feed or a script brought their record, an email or a right they hold. Look at these first. Harbor knows only
    /// the last import of each, so false does not say that nothing of it came that way.
    pub from_a_program: bool,
    /// Why you cannot confirm it. `child`: they are under 18 and would sign or pay for somebody. `club`: a club that you do not
    /// look after knows them or somebody they act for. Null when you can.
    pub why: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct EmailsToConfirm {
    pub rows: Vec<EmailToConfirm>,
    #[serde(flatten)]
    pub place: ListPlace,
}

const PAGE: usize = 100;

/// Everybody of `people.open_person` who has something open on this day.
macro_rules! waits {
    ($sample:literal) => {
        concat!(
            "people.open_person r ",
            $sample,
            " JOIN (SELECT platform.today(NULL) AS day OFFSET 0) d ON r.open_until >= d.day
               OR r.email_open AND (NOT r.by_day OR people.acts_for(r.id) <> '{}' OR people.pays_for(r.id) <> '{}')"
        )
    };
}

/// Whether these clubs look after them. The last part is the exact one.
macro_rules! known {
    ($clubs:literal) => {
        concat!(
            "(r.one_club = ANY(",
            $clubs,
            ") OR r.one_club IS NULL AND (r.clubs && ",
            $clubs,
            " OR r.plan_ids && ARRAY(SELECT plan_id FROM catalog.plan_reach WHERE cardinality(clubs) = 0 OR clubs && ",
            $clubs,
            ")) AND (SELECT count(*) FROM (SELECT r.id) x (who) JOIN people.listed r ON r.id = x.who AND ",
            looked_after_by!($clubs),
            ") = 1)"
        )
    };
}

macro_rules! too_young {
    ($day:literal) => {
        concat!("(r.grown_on > ", $day, " AND r.grown_until >= ", $day, ")")
    };
}

const LIST: List = List {
    name: "emails-to-confirm",
    from: waits!("{sample}"),
    mine: known!("{}"),
    at: known!("{}"),
    many: None,
    search: "r.words LIKE {}",
    short: "r.last_name LIKE {} OR r.first_name LIKE {}",
    fields: &[
        Field::new("first", Holds::Text).sort(&["CASE WHEN r.from_program THEN '0' ELSE '1' END", "r.last_name", "r.first_name"]),
        Field::new("name", Holds::Text).sort(&["r.last_name", "r.first_name"]),
        Field::new("club", Holds::Text).join("LEFT JOIN platform.club home ON home.id = r.home_club_id").sort(&[
            "coalesce(lower(home.name), '')",
            "r.last_name",
            "r.first_name",
        ]),
        Field::new("club_id", Holds::Id).is("r.home_club_id = ANY({})"),
        Field::new("right", Holds::OneOf(&["view", "book_for", "pay_for", "sign_for", "pick_up"])).is("r.rights && {}"),
        Field::new("open", Holds::OneOf(&["email", "right"])).is("'email' = ANY({}) AND r.email_open OR 'right' = ANY({}) AND r.open_until >= {today}"),
        Field::new("why", Holds::OneOf(&["ready", "child", "club"])).is(concat!(
            "'child' = ANY({}) AND ",
            too_young!("{today}"),
            " OR 'club' = ANY({}) AND NOT ",
            too_young!("{today}"),
            " AND ",
            others_say!("ARRAY(SELECT jsonb_array_elements_text({found})::uuid)", "r.id"),
            " OR 'ready' = ANY({}) AND NOT ",
            too_young!("{today}"),
            " AND NOT ",
            others_say!("ARRAY(SELECT jsonb_array_elements_text({found})::uuid)", "r.id")
        )),
        Field::new("from_a_program", Holds::Yes).is("r.from_program"),
        // Without those who only have rights that are confirmed together with the others of their import.
        Field::new("apart", Holds::Yes).is(concat!(
            "r.email_open OR r.alone_until >= {today} OR ",
            too_young!("{today}"),
            " OR ",
            others_say!("ARRAY(SELECT jsonb_array_elements_text({found})::uuid)", "r.id")
        )),
    ],
    usual: "first",
    sums: &[],
};

/// A page of the emails of people who act or pay for others, and of rights over somebody, that nobody at the club has decided
/// about. With such an email somebody signs in and sees what is theirs. They act for nobody, and freeze or cancel no
/// membership that others are on. With such a right they act for nobody it is over. Somebody is here without a name in
/// `acts_for`, `pays_for` or `rights` when it is about a person whom only other clubs know. `where=apart:is:yes` leaves out the
/// rights that can be confirmed together with the others of their import, which `listImportsWithRights` counts.
#[utoipa::path(get, path = "/v1/emails-to-confirm/page", operation_id = "pageEmailsToConfirm", tag = "People", params(Ask),
    responses((status = 200, body = EmailsToConfirm), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<EmailsToConfirm>> {
    let (asked, mine, others) = question(&app, &caller, &ask).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let sql = concat!(
        "SELECT p.id, p.first_name || ' ' || p.last_name AS name, p.birth_date, home.name AS club, people.undecided_emails(p.id) AS emails, r.from_program AS from_a_program, r.rights AS may,
           (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS email,
           (SELECT coalesce(jsonb_agg(jsonb_build_object('email', s.email, 'people', s.people) ORDER BY s.email), '[]') FROM (
              SELECT c.email, (SELECT count(DISTINCT o.id) FROM people.person_contact x JOIN people.person o ON o.id = x.person_id AND o.status = 'active'
                WHERE lower(x.value) = c.email AND x.kind = 'email' AND x.ended_at IS NULL AND people.at_clubs(o.id, $1)) AS people
              FROM (SELECT DISTINCT lower(value) AS email FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL) c) s WHERE s.people > 1) AS shared,
           (SELECT coalesce(jsonb_agg(jsonb_build_object('id', x.id, 'version', t.version, 'person_id', o.id, 'name', o.first_name || ' ' || o.last_name, 'rights', t.rights, 'ends_on', t.ends_on, 'why', nullif(x.why, 'ready'))
               ORDER BY o.first_name, x.id), '[]') FROM (SELECT r.id, r.import_id, ",
        why!("$3::uuid[]"),
        " AS why FROM ",
        open!(""),
        " WHERE r.holder_id = p.id) x JOIN people.relationship t ON t.id = x.id JOIN people.person o ON o.id = t.to_person_id
             WHERE NOT ($4 AND x.import_id IS NOT NULL AND x.why = 'ready') AND people.at_clubs(o.id, $1)) AS rights,
           ARRAY(SELECT o.first_name || ' ' || o.last_name FROM people.person o WHERE o.id = ANY(people.acts_for(p.id)) AND people.at_clubs(o.id, $1) ORDER BY 1) AS acts_for,
           ARRAY(SELECT o.first_name || ' ' || o.last_name FROM people.person o WHERE o.id = ANY(people.pays_for(p.id)) AND people.at_clubs(o.id, $1) ORDER BY 1) AS pays_for,
           CASE WHEN ",
        too_young!("d.day"),
        " THEN 'child' WHEN ",
        others_say!("$3::uuid[]", "r.id"),
        " THEN 'club' END AS why FROM ",
        waits!(""),
        " JOIN people.person p ON p.id = r.id LEFT JOIN platform.club home ON home.id = r.home_club_id WHERE r.id = ANY($2) ORDER BY array_position($2, r.id)"
    );
    let rows = sqlx::query_as(sql).bind(mine).bind(ids).bind(others).bind(ask.uses(&["apart"])).fetch_all(&app.pool).await?;
    Ok(Json(EmailsToConfirm { rows, place }))
}

/// Places spread over the list of emails to confirm, for moving through it quickly.
#[utoipa::path(get, path = "/v1/emails-to-confirm/marks", operation_id = "markEmailsToConfirm", tag = "People", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let (asked, ..) = question(&app, &caller, &ask).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

async fn question(app: &App, caller: &Caller, ask: &Ask) -> Result<(Asked, Option<Vec<Uuid>>, Vec<Uuid>)> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    let mut db = app.pool.acquire().await?;
    let others = unconfirmed::others(&mut db, &mine).await?;
    Ok((LIST.read(&mut db, ask, mine.clone()).await?.with(json!(others)), mine, others))
}

/// The clubs that are in both.
pub(crate) fn in_both(one: Option<Vec<Uuid>>, other: Option<Vec<Uuid>>) -> Option<Vec<Uuid>> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.into_iter().filter(|c| other.contains(c)).collect()),
        (one, other) => one.or(other),
    }
}

/// Emails of one person that you looked at.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct TheirEmails {
    pub person_id: Uuid,
    #[schema(example = json!(["ada@example.com"]))]
    pub emails: Vec<String>,
}

/// Rights of one person that you looked at.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct RightSeen {
    pub id: Uuid,
    pub version: i32,
}

/// What you looked at of one person.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct TheirsConfirmed {
    pub person_id: Uuid,
    #[serde(default)]
    #[schema(example = json!(["ada@example.com"]))]
    pub emails: Vec<String>,
    #[serde(default)]
    pub rights: Vec<RightSeen>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EmailsConfirmed {
    /// Up to 100 people, each with every email that `pageEmailsToConfirm` gave for them, and with those of the rights that
    /// they do hold. A right you leave out goes on waiting. End one that is wrong with `endRelationship`.
    pub people: Vec<TheirsConfirmed>,
    /// How you know. It stays in the history of each of them, with your name and the time.
    #[schema(example = "Compared with the signed forms", max_length = 200)]
    pub how: String,
}

#[derive(Serialize, ToSchema)]
pub struct EmailProblem {
    pub person_id: Uuid,
    pub detail: String,
}

#[derive(Serialize, ToSchema)]
pub struct EmailsDone {
    pub confirmed: i64,
    /// Those that stay as they were, with the reason.
    pub refused: Vec<EmailProblem>,
}

/// Say that these emails are theirs and that they do hold these rights, after you looked at them. From then on they act for
/// those they hold confirmed rights over. A person who signed in within the last ten minutes does this, and only one who
/// looks after members at every club that knows them or anybody they hold rights over.
#[utoipa::path(post, path = "/v1/emails-to-confirm", operation_id = "confirmEmails", tag = "People", request_body = EmailsConfirmed,
    responses((status = 200, body = EmailsDone), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn confirm(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<EmailsConfirmed>) -> Result<Answer> {
    // The answer names emails, as the list does.
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    caller.proved_person()?;
    let Json(body) = body?;
    let how = explained(&body.how)?;
    if body.people.is_empty() || body.people.len() > PAGE {
        return Err(Error::invalid("people", format!("Choose between 1 and {PAGE}.")));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/emails-to-confirm").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    people::lock(tx, &body.people.iter().map(|p| p.person_id).collect::<Vec<_>>()).await?;
    let mut done = EmailsDone { confirmed: 0, refused: Vec::new() };
    for them in &body.people {
        // What is refused for one of them leaves the others as they are.
        let mut one = Connection::begin(&mut **tx).await?;
        match confirm_one(&mut one, &caller, &mine, them, how).await {
            Ok(()) => {
                one.commit().await?;
                done.confirmed += 1;
            }
            Err(Error::Told(p)) => {
                one.rollback().await?;
                done.refused.push(EmailProblem { person_id: them.person_id, detail: p.detail });
            }
            Err(e) => return Err(e),
        }
    }
    change.finish(&app, Answer::unversioned(StatusCode::OK, &done)?).await
}

async fn confirm_one(tx: &mut PgConnection, caller: &Caller, mine: &Option<Vec<Uuid>>, them: &TheirsConfirmed, how: &str) -> Result<()> {
    if people::known_at(tx, them.person_id, mine).await? != them.person_id {
        return Err(Error::conflict("Their record was made one with another. Look at them again."));
    }
    let open = undecided(tx, them.person_id).await?;
    if open.iter().any(|e| !them.emails.iter().any(|s| s.trim().to_lowercase() == *e)) {
        return Err(Error::conflict(format!("They have {} too by now. Look at them again.", open.join(" and "))));
    }
    // Rights over somebody are confirmed by whoever could give them.
    all_agree(tx, caller, them.person_id, mine).await?;
    let mut sure = Vec::new();
    for seen in &them.rights {
        let now = family::tie(tx, seen.id).await?;
        if now.from_person_id != them.person_id || now.version != seen.version {
            return Err(Error::conflict("Their rights were changed since. Look at them again."));
        }
        family::both_ours(tx, &now, mine).await?;
        family::old_enough(tx, now.from_person_id, "Whoever holds them", &now.rights).await?;
        sure.push(now.id);
    }
    family::confirm_ties(tx, &caller.actor(), &sure, &json!({ "reason": how })).await?;
    decide(tx, caller, them.person_id, mine, &open, how).await
}

pub(crate) fn explained(how: &str) -> Result<&str> {
    let how = how.trim();
    if how.is_empty() || how.chars().count() > 200 {
        return Err(Error::invalid("how", "Say how you know, in up to 200 characters."));
    }
    if harbor_core::check::holds_card_number(how) {
        return Err(Error::invalid("how", "This seems to hold a card number. Never write one here."));
    }
    Ok(how)
}
