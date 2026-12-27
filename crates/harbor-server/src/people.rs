use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::change::{self, Answer, Begin, audit, event};
use crate::db::fixed;
use crate::emails;
use crate::error::{Error, Problem, Result, Sent};
use crate::lists;
use crate::people_find;

#[derive(Serialize, FromRow, ToSchema)]
pub struct PersonRow {
    pub id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub preferred_name: Option<String>,
    pub birth_date: Option<NaiveDate>,
    pub status: String,
    pub home_club: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// The plan of their most current membership.
    pub plan: Option<String>,
    pub membership_state: Option<String>,
    /// What they owe across clubs, when it is all in one currency. Empty for someone without an account of their own, and for
    /// whoever does not see the billing of a club.
    pub owes_minor: Option<i64>,
    pub currency: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PersonPage {
    pub people: Vec<PersonRow>,
    /// Send this back as `after` for more.
    pub next: Option<String>,
    /// How many match, counted up to 1,000.
    pub count: i64,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Find {
    /// A name, an email, a phone, or a key from an old system.
    pub search: Option<String>,
    pub club_id: Option<Uuid>,
    /// `active`, `frozen`, `pending`, `ended`, `none` for people with no membership, or
    /// what needs attention: `owes`, `ending_soon`, `no_payment_method`, `no_guardian`, `nobody_covered`, `endless_freeze`.
    pub standing: Option<String>,
    pub after: Option<String>,
    pub limit: Option<i64>,
}

const STANDINGS: &[&str] =
    &["active", "frozen", "pending", "ended", "none", "owes", "ending_soon", "no_payment_method", "no_guardian", "nobody_covered", "endless_freeze"];

type Cursor = (String, String, Uuid);

fn read_cursor(text: &str) -> Option<Cursor> {
    serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(text).ok()?).ok()
}

/// Who owes and who has no way to pay is about the money of a club, so finding them takes `billing.read`.
const MONEY: &[&str] = &["owes", "no_payment_method"];

/// Makes a search word safe inside a LIKE pattern.
pub fn like(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}

/// Puts one standing into a question about `people.listed r`. Each is asked from the side that has the fewest rows. Who owes
/// counts at the club the money is owed to, which need not be their home club. The arrays are worked out once, not for each person.
fn standing(q: &mut QueryBuilder<Postgres>, code: Option<&str>, club: Option<Uuid>, mine: &Option<Vec<Uuid>>) {
    let Some(code) = code else {
        q.push("true");
        return at(q, club, mine);
    };
    q.push(match code {
        "active" => "r.state = 'active'",
        "none" => "r.state = 'none'",
        "owes" => "r.id IN (SELECT person_id FROM billing.owing WHERE open_minor > 0",
        "ending_soon" => {
            "r.id = ANY (ARRAY(SELECT a.person_id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
               WHERE m.state = 'active' AND m.ends_on BETWEEN (SELECT platform.today("
        }
        "nobody_covered" => "r.pays_for_nobody",
        "no_payment_method" => people_find::NO_WAY,
        "no_guardian" => people_find::NO_GUARDIAN,
        "endless_freeze" => people_find::NO_END,
        _ => "r.id IN (SELECT o.person_id FROM memberships.membership m JOIN memberships.membership_person o ON o.membership_id = m.id WHERE m.state = ",
    });
    match code {
        "frozen" | "pending" | "ended" => {
            q.push_bind(code.to_string()).push(")");
        }
        "ending_soon" => {
            q.push_bind(club).push(")) AND (SELECT platform.today(").push_bind(club).push(")) + 30))");
        }
        "owes" => {
            if let Some(club) = club {
                q.push(" AND club_id = ").push_bind(club);
            }
            if let Some(mine) = mine {
                q.push(" AND club_id = ANY(").push_bind(mine.clone()).push(")");
            }
            q.push(")");
        }
        _ => {}
    }
    at(q, club.filter(|_| code != "owes"), mine);
}

/// At home at one club, and looked after by these.
fn at(q: &mut QueryBuilder<Postgres>, home: Option<Uuid>, mine: &Option<Vec<Uuid>>) {
    if let Some(club) = home {
        q.push(" AND r.home_club_id = ").push_bind(club);
    }
    if let Some(mine) = mine {
        people_find::looked_after(q.push(" AND "), mine);
    }
}

/// So many people are found first and then sorted. Any more are read in the order of their names until a page is full.
const FEW: i64 = 100_000;

/// Find people. What they owe, and finding people by it, takes `billing.read`.
#[utoipa::path(get, path = "/v1/people", operation_id = "findPeople", tag = "People", params(Find), responses((status = 200, body = PersonPage)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<Find>) -> Result<Json<PersonPage>> {
    let mine = caller.clubs("people.read")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let digits = search
        .as_deref()
        .map(|s| s.chars().filter(char::is_ascii_digit).collect::<String>())
        .filter(|d| d.len() >= 4 && search.as_deref().is_some_and(|s| s.chars().all(|c| c.is_ascii_digit() || " +-().".contains(c))));
    if let Some(s) = &q.standing
        && !STANDINGS.contains(&s.as_str())
    {
        return Err(Error::invalid("standing", "That is not a standing people can be filtered by."));
    }
    let bills = caller.clubs_or_none("billing.read");
    let mine = match q.standing.as_deref() {
        Some(s) if MONEY.contains(&s) => overlap(mine, caller.clubs("billing.read")?),
        _ => mine,
    };
    let after = match q.after.as_deref() {
        None => None,
        Some(text) => Some(read_cursor(text).ok_or_else(|| Error::invalid("after", "Start from the first page again."))?),
    };
    let (club, code) = (q.club_id, q.standing);
    let ask = |q: &mut QueryBuilder<Postgres>| {
        q.push("FROM people.listed r WHERE ");
        standing(q, code.as_deref(), club, &mine);
        if let Some(search) = &search {
            // The index knows nothing of one or two letters. The members of one club are read instead.
            let short = search.chars().count() < 3 && (club.is_some() || mine.is_some());
            q.push(if short { " AND (r.words || '' LIKE " } else { " AND (r.words LIKE " }).push_bind(like(search));
            if let Some(digits) = &digits {
                q.push(" OR r.words LIKE ").push_bind(like(digits));
            }
            if let Ok(id) = search.parse::<Uuid>() {
                q.push(" OR r.id = ").push_bind(id).push(" OR r.id = (SELECT merged_into FROM people.person WHERE id = ").push_bind(id).push(")");
            }
            q.push(")");
        }
    };
    let mut guess = QueryBuilder::new(format!("{} ", lists::GUESS));
    ask(&mut guess);
    let few = lists::about(&mut *app.pool.acquire().await?, guess).await? < FEW;
    let mut page = QueryBuilder::new("WITH page AS (SELECT * FROM (SELECT r.id AS at, r.last_name AS last, r.first_name AS first ");
    ask(&mut page);
    if let Some((last, first, id)) = after {
        page.push(" AND (r.last_name, r.first_name, r.id) > (").push_bind(last).push(", ").push_bind(first).push(", ").push_bind(id).push(")");
    }
    // Found first and sorted then, unless they are too many for that.
    page.push(if few { " OFFSET 0) x" } else { ") x" }).push(" ORDER BY last, first, at LIMIT ").push_bind(limit + 1);
    page.push(
        ")
         SELECT p.id, p.first_name, p.last_name, p.preferred_name, p.birth_date, p.status, c.name AS home_club,
           (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS email,
           (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'phone' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS phone,
           m.plan, m.state AS membership_state, owed.owes_minor, owed.currency
         FROM page JOIN people.person p ON p.id = page.at
         LEFT JOIN platform.club c ON c.id = p.home_club_id
         LEFT JOIN LATERAL (
           SELECT pl.name AS plan, ms.state FROM memberships.membership_person mp
           JOIN memberships.membership ms ON ms.id = mp.membership_id JOIN catalog.plan pl ON pl.id = ms.plan_id
           WHERE mp.person_id = p.id
           ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], ms.state), ms.starts_on DESC LIMIT 1) m ON true
         LEFT JOIN LATERAL (
           SELECT coalesce(sum(s.net) FILTER (WHERE s.net > 0), sum(s.net))::bigint AS owes_minor, coalesce(min(s.currency) FILTER (WHERE s.net <> 0), min(s.currency)) AS currency
           FROM (SELECT a.currency::text AS currency, coalesce(sum(l.amount_minor), 0) AS net
             FROM billing.account a LEFT JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable'
             WHERE a.person_id = p.id AND (",
    );
    page.push_bind(&bills).push("::uuid[] IS NULL OR a.club_id = ANY(").push_bind(&bills).push(
        ")) GROUP BY a.id) s
           HAVING count(*) > 0 AND count(DISTINCT s.currency) FILTER (WHERE s.net <> 0) <= 1) owed ON true
         ORDER BY page.last, page.first, page.at",
    );
    let mut count = QueryBuilder::new("SELECT count(*) FROM (SELECT 1 ");
    ask(&mut count);
    count.push(" LIMIT 1000) x");
    let (mut people, count): (Vec<PersonRow>, i64) =
        tokio::try_join!(page.build_query_as().persistent(false).fetch_all(&app.pool), count.build_query_scalar().persistent(false).fetch_one(&app.pool))?;
    let more = people.len() as i64 > limit;
    people.truncate(limit as usize);
    let next = match people.last() {
        Some(p) if more => {
            let cursor: Cursor = (p.last_name.to_lowercase(), p.first_name.to_lowercase(), p.id);
            Some(BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor)?))
        }
        _ => None,
    };
    Ok(Json(PersonPage { people, next, count }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Contact {
    pub id: Uuid,
    pub kind: String,
    pub value: Option<String>,
    pub label: Option<String>,
    pub line1: Option<String>,
    pub line2: Option<String>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub postal_code: Option<String>,
    pub country: Option<String>,
    pub is_primary: bool,
    /// Whether a person at the club decided that this email is theirs. Until then they act for nobody new with it, and for
    /// nobody at all when a key, a feed or the member brought it. Null for what is no email.
    pub decided: Option<bool>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct HouseholdPerson {
    pub household_id: Uuid,
    pub household_name: String,
    pub person_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub birth_date: Option<NaiveDate>,
    pub role: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Relation {
    pub id: Uuid,
    /// How it reads from this person, such as "Guardian of".
    pub reads: String,
    pub person_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub rights: Vec<String>,
    /// Whether this person holds the rights, or the other one does.
    pub holds: bool,
    pub ends_on: Option<NaiveDate>,
    /// Nobody at the club has confirmed these rights yet. Do not act on them, such as when a child is picked up.
    pub unconfirmed: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Freeze {
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub reason: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Covered {
    pub person_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub role: String,
}

#[derive(Serialize, ToSchema)]
pub struct Membership {
    #[serde(flatten)]
    pub terms: MembershipTerms,
    pub people: Vec<Covered>,
    pub freezes: Vec<Freeze>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct MembershipTerms {
    pub id: Uuid,
    pub plan: String,
    pub billing_cadence: String,
    pub club: String,
    pub state: String,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub commitment_ends_on: Option<NaiveDate>,
    pub billed_through: Option<NaiveDate>,
    /// What it costs now. Empty for whoever may not see memberships.
    pub amount_minor: Option<i64>,
    pub currency: String,
    pub payer_id: Uuid,
    pub payer_name: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Account {
    pub id: Uuid,
    pub club: String,
    pub currency: String,
    /// What is owed. Negative when there is credit.
    pub owes_minor: i64,
    /// What is charged by itself.
    pub pays_with: Option<String>,
    pub pays_with_expires_on: Option<NaiveDate>,
    /// `chosen` when one is charged by itself, `none_chosen` when some are stored and none of them is the usual one, or `none_stored`.
    pub way_to_pay: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Note {
    pub id: Uuid,
    pub body: String,
    pub author: Option<String>,
    pub written_at: DateTime<Utc>,
    pub club_id: Option<Uuid>,
    /// `everyone`, or `club` for staff of that club only.
    pub visible_to: String,
    /// Comes up at the front desk until someone has dealt with it.
    pub at_desk: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct OldId {
    pub system: String,
    pub value: String,
}

/// Something staff should know or do.
#[derive(Serialize, ToSchema)]
pub struct Flag {
    /// `stop`, `warn` or `info`.
    pub level: String,
    pub code: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Profile {
    pub id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub preferred_name: Option<String>,
    pub birth_date: Option<NaiveDate>,
    /// What staff said when there is no birth date. Null when nobody said anything.
    pub adult_said: Option<bool>,
    /// Whether they count as an adult today: by the birth date, else by what staff said, else by the rest of the record.
    pub adult: bool,
    pub category: Option<String>,
    pub home_club_id: Option<Uuid>,
    pub home_club: Option<String>,
    pub status: String,
    pub joined_on: Option<NaiveDate>,
    pub version: i32,
}

#[derive(Serialize, ToSchema)]
pub struct Person {
    #[serde(flatten)]
    pub profile: Profile,
    pub flags: Vec<Flag>,
    pub contacts: Vec<Contact>,
    pub household: Vec<HouseholdPerson>,
    pub relationships: Vec<Relation>,
    pub memberships: Vec<Membership>,
    pub accounts: Vec<Account>,
    pub notes: Vec<Note>,
    pub old_ids: Vec<OldId>,
}

/// The id a person has now. It is another one when their record was made one with a second record.
pub async fn now(db: &mut PgConnection, id: Uuid) -> Result<Uuid> {
    let row: Option<(Uuid,)> = sqlx::query_as("SELECT coalesce(merged_into, id) FROM people.person WHERE id = $1").bind(id).fetch_optional(db).await?;
    row.map(|r| r.0).ok_or_else(|| Error::not_found("person"))
}

pub(crate) async fn profile(db: &mut PgConnection, id: Uuid, lock: bool) -> Result<Profile> {
    let sql = format!(
        "SELECT p.id, p.first_name, p.last_name, p.preferred_name, p.birth_date, p.adult_said, people.is_adult(p) AS adult, p.category, p.home_club_id,
           (SELECT name FROM platform.club WHERE id = p.home_club_id) AS home_club, p.status, p.joined_on, p.version
         FROM people.person p WHERE p.id = $1 {}",
        if lock { "FOR UPDATE" } else { "" }
    );
    sqlx::query_as(fixed(sql)).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("person"))
}

/// The id this person has now, when they are known at one of these clubs. None is every club. Someone at
/// another club is as good as not there.
pub async fn known_at(db: &mut PgConnection, id: Uuid, clubs: &Option<Vec<Uuid>>) -> Result<Uuid> {
    let id = now(db, id).await?;
    let (there,): (bool,) = sqlx::query_as("SELECT people.at_clubs($1, $2)").bind(id).bind(clubs).fetch_one(db).await?;
    if there { Ok(id) } else { Err(Error::not_found("person")) }
}

/// The same for someone a request names. Whoever a caller can open the page of, they can book for and sell to.
/// A caller who sees no people at all, such as a key that only books, goes by the clubs where they may do this.
pub async fn seen(db: &mut PgConnection, caller: &Caller, doing: &str, id: Uuid) -> Result<Uuid> {
    let clubs = caller.clubs("people.read").or_else(|_| caller.clubs(doing))?;
    known_at(db, id, &clubs).await
}

/// Says that there is nobody by that id in the words of a form.
pub fn no_such(field: &str) -> impl FnOnce(Error) -> Error {
    move |e| if matches!(e, Error::Told(_)) { Error::invalid(field, "There is no such person.") } else { e }
}

/// One person, with everything staff need to help them. Their accounts, and what is said about them, take `accounts.read`.
#[utoipa::path(get, path = "/v1/people/{id}", operation_id = "readPerson", tag = "People", params(("id" = Uuid, Path)),
    responses((status = 200, body = Person), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    let mine = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = known_at(&mut db, id, &mine).await?;
    let profile = profile(&mut db, id, false).await?;
    let contacts: Vec<Contact> = sqlx::query_as(
        "SELECT id, kind, value, label, line1, line2, city, region, postal_code, country::text AS country, is_primary,
           CASE WHEN kind = 'email' THEN lower(value) <> ALL(people.undecided_emails($1)) END AS decided
         FROM people.person_contact WHERE person_id = $1 AND ended_at IS NULL
         ORDER BY array_position(ARRAY['email', 'phone', 'address'], kind), is_primary DESC, id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let household: Vec<HouseholdPerson> = sqlx::query_as(
        "SELECT h.id AS household_id, h.name AS household_name, p.id AS person_id, p.first_name, p.last_name, p.birth_date, o.role
         FROM people.household_member me JOIN people.household h ON h.id = me.household_id
         JOIN people.household_member o ON o.household_id = h.id AND o.left_on IS NULL
         JOIN people.person p ON p.id = o.person_id
         WHERE me.person_id = $1 AND me.left_on IS NULL
         ORDER BY h.id, array_position(ARRAY['primary', 'partner', 'child', 'other'], o.role), p.birth_date, p.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let relationships: Vec<Relation> = sqlx::query_as(
        "SELECT r.id, k.name AS reads, p.id AS person_id, p.first_name, p.last_name, r.rights, true AS holds, r.ends_on, NOT r.confirmed AND r.rights <> '{}' AS unconfirmed
         FROM people.relationship r JOIN people.relationship_kind k ON k.code = r.kind JOIN people.person p ON p.id = r.to_person_id
         WHERE r.from_person_id = $1 AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL))
         UNION ALL
         SELECT r.id, k.inverse_name, p.id, p.first_name, p.last_name, r.rights, false, r.ends_on, NOT r.confirmed AND r.rights <> '{}'
         FROM people.relationship r JOIN people.relationship_kind k ON k.code = r.kind JOIN people.person p ON p.id = r.from_person_id
         WHERE r.to_person_id = $1 AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL))
         ORDER BY holds DESC, first_name, id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let prices = caller.clubs_or_none("memberships.read");
    let terms: Vec<MembershipTerms> = sqlx::query_as(
        "SELECT m.id, pl.name AS plan, pl.billing_cadence, c.name AS club, m.state, m.starts_on, m.ends_on, m.commitment_ends_on, m.billed_through,
           CASE WHEN $3::uuid[] IS NULL OR m.club_id = ANY($3) THEN coalesce((SELECT sum(l.amount_minor) FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.starts_on <= greatest(m.starts_on, platform.today(m.club_id))
             AND (l.ends_on IS NULL OR l.ends_on >= greatest(m.starts_on, platform.today(m.club_id)))), 0)::bigint END AS amount_minor,
           a.currency::text AS currency, payer.id AS payer_id, payer.first_name || ' ' || payer.last_name AS payer_name
         FROM memberships.membership m JOIN catalog.plan pl ON pl.id = m.plan_id JOIN platform.club c ON c.id = m.club_id
         JOIN billing.account a ON a.id = m.account_id JOIN people.person payer ON payer.id = a.person_id
         WHERE (a.person_id = $1 OR m.id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = $1)) AND ($2::uuid[] IS NULL OR m.club_id = ANY($2))
         ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id",
    ).bind(id).bind(&mine).bind(&prices).fetch_all(&mut *db).await?;
    let mut memberships = Vec::with_capacity(terms.len());
    for t in terms {
        let people = sqlx::query_as(
            "SELECT p.id AS person_id, p.first_name, p.last_name, mp.role FROM memberships.membership_person mp JOIN people.person p ON p.id = mp.person_id
             JOIN memberships.membership m ON m.id = mp.membership_id WHERE mp.membership_id = $1 AND (mp.ends_on IS NULL OR mp.ends_on >= platform.today(m.club_id) OR $2) ORDER BY mp.role DESC, p.birth_date, p.id",
        )
        .bind(t.id)
        .bind(t.state == "ended")
        .fetch_all(&mut *db)
        .await?;
        let freezes = sqlx::query_as("SELECT starts_on, ends_on, reason FROM memberships.membership_freeze WHERE membership_id = $1 ORDER BY starts_on DESC")
            .bind(t.id)
            .fetch_all(&mut *db)
            .await?;
        memberships.push(Membership { terms: t, people, freezes });
    }
    let accounts: Vec<Account> = sqlx::query_as(
        "SELECT a.id, c.name AS club, a.currency::text AS currency,
           coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable'), 0)::bigint AS owes_minor,
           pm.label AS pays_with, pm.expires_on AS pays_with_expires_on,
           CASE WHEN pm.label IS NOT NULL THEN 'chosen' WHEN EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = a.id AND ended_at IS NULL) THEN 'none_chosen' ELSE 'none_stored' END AS way_to_pay
         FROM billing.account a JOIN platform.club c ON c.id = a.club_id
         LEFT JOIN LATERAL (SELECT coalesce(label, initcap(kind)) AS label, expires_on FROM billing.payment_method WHERE account_id = a.id AND is_default) pm ON true
         WHERE a.person_id = $1 AND ($2::uuid[] IS NULL OR a.club_id = ANY($2)) ORDER BY c.name, a.id",
    ).bind(id).bind(overlap(mine.clone(), caller.clubs_or_none("accounts.read"))).fetch_all(&mut *db).await?;
    let notes: Vec<Note> = sqlx::query_as(
        "SELECT id, body, author, written_at, club_id, visible_to, at_desk FROM people.person_note
         WHERE person_id = $1 AND (visible_to = 'everyone' OR $2::uuid[] IS NULL OR club_id = ANY($2)) ORDER BY written_at DESC, id DESC",
    )
    .bind(id)
    .bind(&mine)
    .fetch_all(&mut *db)
    .await?;
    let old_ids: Vec<OldId> =
        sqlx::query_as("SELECT system, value FROM people.person_external_ref WHERE person_id = $1 ORDER BY system, value").bind(id).fetch_all(&mut *db).await?;
    let flags = flags(&profile, &memberships, &accounts, &relationships, crate::db::today(&mut db, profile.home_club_id).await?);
    let version = profile.version;
    let person = Person { profile, flags, contacts, household, relationships, memberships, accounts, notes, old_ids };
    Ok(([(header::ETAG, change::etag(version)?)], Json(person)).into_response())
}

fn short(date: NaiveDate) -> String {
    date.to_string()
}

pub fn age(birth: NaiveDate, today: NaiveDate) -> Option<u32> {
    today.years_since(birth)
}

/// What needs attention, worst first.
fn flags(who: &Profile, memberships: &[Membership], accounts: &[Account], ties: &[Relation], today: NaiveDate) -> Vec<Flag> {
    let mut out = Vec::new();
    let mut add = |level: &str, code: &str, text: String| out.push(Flag { level: level.into(), code: code.into(), text });
    if who.status == "closed" {
        add("stop", "closed", "This record is closed.".into());
    }
    for a in accounts.iter().filter(|a| a.owes_minor > 0) {
        let amount = harbor_core::money::format(a.owes_minor, &a.currency);
        add("stop", "owes", format!("Owes {amount} {} at {}.", a.currency, a.club));
    }
    let signs: Vec<&Relation> = ties.iter().filter(|t| !t.holds && t.rights.iter().any(|r| r == "sign_for")).collect();
    if !who.adult && signs.iter().all(|t| t.unconfirmed) {
        let says =
            if signs.is_empty() { "A child with nobody recorded who can sign for them." } else { "Nobody has confirmed yet who can sign for this child." };
        add("warn", "no_guardian", says.into());
    }
    for m in memberships.iter().map(|m| (&m.terms, &m.freezes)) {
        let (t, freezes) = m;
        if t.state == "frozen" {
            let until = freezes.iter().find(|f| f.starts_on <= today && f.ends_on.is_none_or(|e| e >= today)).and_then(|f| f.ends_on);
            add(
                "warn",
                "frozen",
                match until {
                    Some(d) => format!("{} is frozen until {}.", t.plan, short(d)),
                    None => format!("{} is frozen with no end date.", t.plan),
                },
            );
        }
        if t.state == "active"
            && let Some(end) = t.ends_on
        {
            add("warn", "ending", format!("{} ends on {}.", t.plan, short(end)));
        }
        if t.state == "pending" {
            add("info", "starting", format!("{} starts on {}.", t.plan, short(t.starts_on)));
        }
        let pays =
            t.payer_id == who.id && matches!(t.state.as_str(), "active" | "frozen") && t.amount_minor.is_some_and(|a| a > 0) && t.billing_cadence != "once";
        let account = accounts.iter().find(|a| a.club == t.club && a.currency == t.currency);
        if pays && let Some(a) = account {
            if a.pays_with.is_none() {
                let is = if a.way_to_pay == "none_chosen" { "chosen" } else { "stored" };
                add("warn", "no_payment_method", format!("No way to pay is {is} for {}.", t.plan));
            } else if a.pays_with_expires_on.is_some_and(|d| d < today) {
                add("warn", "payment_method_expired", format!("{} has expired.", a.pays_with.as_deref().unwrap_or("The stored way to pay")));
            }
        }
    }
    let rank = |f: &Flag| match f.level.as_str() {
        "stop" => 0,
        "warn" => 1,
        _ => 2,
    };
    out.sort_by_key(rank);
    out
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPerson {
    pub first_name: String,
    pub last_name: String,
    pub preferred_name: Option<String>,
    pub birth_date: Option<NaiveDate>,
    pub home_club_id: Option<Uuid>,
    pub email: Option<String>,
    pub phone: Option<String>,
}

fn name(field: &str, value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(Error::invalid(field, "This is needed."));
    }
    if value.chars().count() > 200 {
        return Err(Error::invalid(field, "This is longer than 200 characters."));
    }
    Ok(value.into())
}

fn birth(date: Option<NaiveDate>) -> Result<()> {
    match date {
        // Fourteen hours ahead of UTC is the first place where a day begins.
        Some(d) if d > (Utc::now() + chrono::Duration::hours(14)).date_naive() => Err(Error::invalid("birth_date", "This date is in the future.")),
        Some(d) if d.to_string().as_str() < "1900-01-01" => Err(Error::invalid("birth_date", "This date is before 1900.")),
        _ => Ok(()),
    }
}

async fn club_exists(db: &mut PgConnection, club: Option<Uuid>) -> Result<()> {
    if let Some(club) = club {
        let found: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM platform.club WHERE id = $1").bind(club).fetch_optional(db).await?;
        found.ok_or_else(|| Error::invalid("home_club_id", "There is no such club."))?;
    }
    Ok(())
}

/// Add a person. Their email counts as decided only when somebody adds them who signed in within the last ten minutes.
#[utoipa::path(post, path = "/v1/people", operation_id = "addPerson", tag = "People", request_body = NewPerson,
    responses((status = 201, body = Profile), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewPerson>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let Json(body) = body?;
    match body.home_club_id {
        Some(club) => caller.need_at("people.write", club)?,
        None if mine.is_some() => return Err(Error::invalid("home_club_id", "Choose their home club.")),
        None => {}
    }
    let first = name("first_name", &body.first_name)?;
    let last = name("last_name", &body.last_name)?;
    birth(body.birth_date)?;
    let clean = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let email =
        clean(&body.email).map(|v| harbor_core::check::email(&v).ok_or_else(|| Error::invalid("email", "This is not an email address."))).transpose()?;
    let phone = clean(&body.phone).map(|v| harbor_core::check::phone(&v).ok_or_else(|| Error::invalid("phone", "This is not a phone number."))).transpose()?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/people").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    club_exists(tx, body.home_club_id).await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO people.person (id, first_name, last_name, preferred_name, birth_date, home_club_id, joined_on)
         VALUES ($1, $2, $3, $4, $5, $6, platform.today($6))",
    )
    .bind(id)
    .bind(&first)
    .bind(&last)
    .bind(clean(&body.preferred_name))
    .bind(body.birth_date)
    .bind(body.home_club_id)
    .execute(&mut **tx)
    .await?;
    for (kind, value) in [("email", &email), ("phone", &phone)] {
        if let Some(value) = value {
            sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, $3, $4, true)")
                .bind(Uuid::now_v7())
                .bind(id)
                .bind(kind)
                .bind(value)
                .execute(&mut **tx)
                .await?;
        }
    }
    let made = profile(tx, id, false).await?;
    let actor = caller.actor();
    // Without a fresh sign-in the record is made all the same, and the email opens nothing for others until it is confirmed.
    if caller.proved_person().is_ok() {
        emails::keep(tx, id, email.as_slice(), &actor).await?;
    }
    audit(tx, &actor, "person.created", ("person", id), Some(id), None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "person.created", ("person", id), made.version, json!({})).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

pub(crate) async fn adult(db: &mut PgConnection, id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT people.is_adult(p) FROM people.person p WHERE id = $1").bind(id).fetch_one(db).await?)
}

/// How somebody counts before a change that can make an adult or a child of them.
pub(crate) struct Standing {
    adult: bool,
    /// They can sign in, or somebody holds rights over them, which begin to count the moment they are a child.
    matters: bool,
}

/// In the order everybody takes them, so that two who want the same ones never wait for each other.
pub(crate) async fn lock(db: &mut PgConnection, people: &[Uuid]) -> Result<()> {
    sqlx::query("SELECT 1 FROM people.person WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(people).execute(db).await?;
    Ok(())
}

/// Locked first, so that two changes cannot each see a child and make an adult together.
pub(crate) async fn counts_as(db: &mut PgConnection, id: Uuid) -> Result<Standing> {
    lock(db, &[id]).await?;
    let (adult, matters) =
        sqlx::query_as("SELECT people.is_adult(p), people.could_sign_in(p) OR people.held_by(p.id) <> '{}' FROM people.person p WHERE id = $1")
            .bind(id)
            .fetch_one(db)
            .await?;
    Ok(Standing { adult, matters })
}

/// An adult signs in alone, and nobody acts for them any more. So whatever makes a child an adult asks for somebody who
/// just signed in, and whatever makes a child of somebody who can sign in, or whom somebody holds rights over, asks for a person.
pub(crate) async fn turned(db: &mut PgConnection, caller: &Caller, id: Uuid, was: &Standing) -> Result<()> {
    match (was.adult, adult(db, id).await?) {
        (false, true) => caller.proved_person(),
        (true, false) if was.matters => caller.person().map(|_| ()),
        _ => Ok(()),
    }
}

/// Only the fields you send are changed. Send an empty text to clear one.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct PersonChange {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub preferred_name: Option<String>,
    /// `YYYY-MM-DD`, or empty to clear it.
    pub birth_date: Option<String>,
    pub category: Option<String>,
    pub home_club_id: Option<Uuid>,
}

/// Change a person. Needs `If-Match` with the version you read. Another birth date than the one that is there, and anything
/// that makes an adult of somebody who counts as a child, takes a person who signed in within the last ten minutes. What
/// makes a child of somebody who can sign in, or whom somebody holds rights over, takes a person.
#[utoipa::path(patch, path = "/v1/people/{id}", operation_id = "changePerson", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = PersonChange,
    responses((status = 200, body = Profile), (status = 403, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<PersonChange>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let route = format!("PATCH /v1/people/{id} {expected}");
    let mut change = match change::begin(&app, &caller, &headers, &body, &route).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let id = known_at(tx, id, &mine).await?;
    let before = profile(tx, id, true).await?;
    if let Some(to) = body.home_club_id.filter(|to| Some(*to) != before.home_club_id) {
        // Moving someone takes a say at both clubs.
        for club in [Some(to), before.home_club_id].into_iter().flatten() {
            caller.need_at("people.write", club)?;
        }
    }
    if before.version != expected {
        return Err(Error::stale());
    }
    let text = |new: &Option<String>, old: &Option<String>| match new.as_deref().map(str::trim) {
        None => old.clone(),
        Some("") => None,
        Some(v) => Some(v.to_string()),
    };
    let first = body.first_name.as_deref().map_or(Ok(before.first_name.clone()), |v| name("first_name", v))?;
    let last = body.last_name.as_deref().map_or(Ok(before.last_name.clone()), |v| name("last_name", v))?;
    let birth_date = match body.birth_date.as_deref().map(str::trim) {
        None => before.birth_date,
        Some("") => None,
        Some(v) => Some(v.parse().map_err(|_| Error::invalid("birth_date", "This is not a date like 2030-01-31."))?),
    };
    birth(birth_date)?;
    if before.birth_date.is_some() && birth_date != before.birth_date {
        caller.proved_person()?;
    }
    let was = counts_as(tx, id).await?;
    club_exists(tx, body.home_club_id).await?;
    sqlx::query(
        "UPDATE people.person SET first_name = $2, last_name = $3, preferred_name = $4, birth_date = $5, category = $6,
           home_club_id = $7, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(first)
    .bind(last)
    .bind(text(&body.preferred_name, &before.preferred_name))
    .bind(birth_date)
    .bind(text(&body.category, &before.category))
    .bind(body.home_club_id.or(before.home_club_id))
    .execute(&mut **tx)
    .await?;
    turned(tx, &caller, id, &was).await?;
    let after = profile(tx, id, false).await?;
    let (old, new) = differences(&before, &after)?;
    if new.is_empty() {
        // Nothing was different, so the version stays as it was.
        sqlx::query("UPDATE people.person SET version = $2 WHERE id = $1").bind(id).bind(before.version).execute(&mut **tx).await?;
        let answer = Answer::new(StatusCode::OK, before.version, &before)?;
        return change.finish(&app, answer).await;
    }
    let actor = caller.actor();
    let changed: Vec<&String> = new.keys().collect();
    event(tx, &actor, "person.updated", ("person", id), after.version, json!({ "changed": changed })).await?;
    audit(tx, &actor, "person.updated", ("person", id), Some(id), Some(old.into()), Some(new.into())).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

type Fields = serde_json::Map<String, Value>;

fn differences(before: &Profile, after: &Profile) -> Result<(Fields, Fields)> {
    let (Value::Object(a), Value::Object(b)) = (serde_json::to_value(before)?, serde_json::to_value(after)?) else {
        return Ok(Default::default());
    };
    let differs = |k: &String| !["version", "home_club_id", "adult"].contains(&k.as_str()) && a.get(k) != b.get(k);
    let pick = |m: &Fields| m.iter().filter(|(k, _)| differs(k)).map(|(k, v)| (k.clone(), v.clone())).collect::<Fields>();
    Ok((pick(&a), pick(&b)))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewNote {
    pub body: String,
    /// The club it is about.
    pub club_id: Option<Uuid>,
    /// Only staff of that club may read it.
    #[serde(default)]
    pub club_only: bool,
    /// Bring it up at the front desk the next time they come in.
    #[serde(default)]
    pub at_desk: bool,
}

/// Write a note about a person.
#[utoipa::path(post, path = "/v1/people/{id}/notes", operation_id = "addNote", tag = "People", params(("id" = Uuid, Path)), request_body = NewNote,
    responses((status = 201, body = Note), (status = 422, body = Problem)))]
pub async fn add_note(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewNote>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let Json(body) = body?;
    let text = body.body.trim();
    if text.is_empty() {
        return Err(Error::invalid("body", "Write something first."));
    }
    if text.chars().count() > 10_000 {
        return Err(Error::invalid("body", "This is longer than 10,000 characters."));
    }
    if harbor_core::check::holds_card_number(text) {
        return Err(Error::invalid("body", "This seems to hold a card number. Never write one in a note."));
    }
    match body.club_id {
        Some(club) => caller.need_at("people.write", club)?,
        None if body.club_only => return Err(Error::invalid("club_id", "Choose the club whose staff may read it.")),
        None => {}
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/people/{id}/notes")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let id = known_at(tx, id, &mine).await?;
    let actor = caller.actor();
    let author = actor["name"].as_str().unwrap_or_default().to_string();
    let note: Note = sqlx::query_as(
        "INSERT INTO people.person_note (id, person_id, body, author, author_id, club_id, visible_to, at_desk) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING id, body, author, written_at, club_id, visible_to, at_desk",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(text)
    .bind(author)
    .bind(caller.id())
    .bind(body.club_id)
    .bind(if body.club_only { "club" } else { "everyone" })
    .bind(body.at_desk)
    .fetch_one(&mut **tx)
    .await?;
    audit(tx, &actor, "note.added", ("person_note", note.id), Some(id), None, None).await?;
    event(tx, &actor, "person.note_added", ("person", id), 1, json!({ "note_id": note.id })).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &note)?;
    change.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_words_cannot_become_patterns() {
        assert_eq!(super::like("50%_a\\"), "%50\\%\\_a\\\\%");
    }
}
