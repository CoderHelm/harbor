//! Members who are signed in to the club's app with the system the club still uses come over to Harbor without typing
//! anything. Their phone shows that sign-in once, and the other system has to say twice that it is theirs. What they get
//! is for coming in and for bookings, and it ends by itself. Nobody is ever found by an email here.

use std::net::{IpAddr, Ipv6Addr};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use harbor_core::acting::{Ended, Settings, SignedIn, find};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::door::{Site, refuse};
use super::limits::{self, count};
use super::oauth::{self, TokenAsk, Tokens};
use super::proof::{self, Proof};
use crate::app::App;
use crate::auth::{Caller, hash, secret};
use crate::change::{Answer, audit, begin_change, expected_version};
use crate::connected::{About, Link, Way, link, way, wire};
use crate::error::{Error, Problem, Result, Sent};
use crate::reader::carry::member_host;

/// What `subject_token_type` says for a sign-in in the system the club still uses.
pub const THEIRS: &str = "urn:harbor:token-type:current-system";
/// How a sign-in that came over stands in `members.session`.
pub const WAY: &str = "handed_over";
const SCOPES: [&str; 2] = ["entry", "bookings"];
/// Two questions, one after the other. The member is not waiting for it.
const WITHIN: Duration = Duration::from_secs(10);
/// A phone shows it again after this long, which gives it another week.
const AGAIN_AFTER: TimeDelta = TimeDelta::days(1);
/// The same phone may ask at once again when the answer was lost.
const LOST_WITHIN: TimeDelta = TimeDelta::minutes(1);
/// After so many that the other system did not know, one after the other and within the time of a pause, nobody comes over for
/// a while. One address waits long before that, so that it never stops the others.
const REFUSED_IN_A_ROW: i32 = 100;
const PAUSE_MINUTES: i32 = 15;
/// Why a sign-in ended that no person ended.
const SWITCHED_OFF: &str = "hand_over_off";
/// The member signed out in the app.
const SIGNED_OUT: &str = "signed_out";

/// The routes such a sign-in is good for. Every other one refuses it, also one that is added later.
pub fn may_call(method: &Method, route: &str) -> bool {
    matches!(
        (method.as_str(), route),
        ("POST", "/v1/me/entry-cards")
            | ("GET", "/v1/me/clubs" | "/v1/me/clubs/{id}/today" | "/v1/me/classes" | "/v1/me/classes/{id}/cover" | "/v1/me/usual-classes")
            | ("GET" | "POST", "/v1/me/bookings")
            | ("DELETE", "/v1/me/bookings/{id}")
            | ("GET", "/v1/me/requests" | "/v1/me/requests/{id}")
    )
}

/// The same answer whatever the reason, so that a stranger learns nothing. Staff read the reason in the activity.
fn by_email() -> Error {
    refuse(400, "sign_in_needed", "Let the member sign in once with a code by email.")
}

struct Asked<'a> {
    app: &'a App,
    site: &'a Site,
    proof: Proof,
    scopes: Vec<String>,
    device: String,
}

impl Asked<'_> {
    fn actor(&self) -> Value {
        // The member said nothing to Harbor here. The app says who it is.
        json!({ "kind": "app", "id": self.site.id, "name": self.site.name })
    }

    /// Writes the reason down. What the phone sent is in no log, since it could be somebody's sign-in.
    async fn refused(&self, person: Option<Uuid>, why: &str) -> Result<Error> {
        let mut tx = self.app.pool.begin().await?;
        match person {
            Some(person) => oauth::refused(&mut tx, &self.actor(), Uuid::now_v7(), person, Some(self.site), why).await?,
            // Anybody can send this, so there is an end to the lines it can write.
            None if limits::full(&mut tx, &[limits::HAND_OVER_NOTED], &self.site.key).await?.is_none() => {
                let after = json!({ "app": self.site.name, "reason": why, "with_id": self.site.id });
                audit(&mut tx, &self.actor(), "member.hand_over_refused", ("app", self.site.id), None, None, Some(after)).await?;
            }
            None => {}
        }
        tx.commit().await?;
        Ok(by_email())
    }
}

#[derive(FromRow)]
struct Before {
    session_id: Uuid,
    app_id: Uuid,
    key_print: String,
    renewed_at: DateTime<Utc>,
    ended_why: Option<String>,
    /// Ended, or its time is over.
    over: bool,
}

/// Turns the sign-in of a member in the other system into one here.
pub async fn swap(app: &App, site: &Site, ask: &TokenAsk, proof: Option<Proof>, headers: &HeaderMap, from: &str) -> Result<Option<Tokens>> {
    if site.run_by.is_some() {
        return Err(refuse(400, "unauthorized_client", "Only the club's own app can do this."));
    }
    let proof = proof.ok_or_else(|| proof::bad("this needs one"))?;
    if !proof.fresh {
        return Err(proof::needs_nonce());
    }
    let asked: Vec<&str> = ask.scope.as_deref().unwrap_or_default().split_whitespace().collect();
    let may = |scope: &str| SCOPES.contains(&scope) && site.scopes.iter().any(|s| s == scope);
    if asked.iter().any(|a| !may(a)) {
        return Err(refuse(400, "invalid_scope", "Such a sign-in is only for entry and bookings, and only where the app may ask for them."));
    }
    let scopes: Vec<String> = SCOPES.iter().filter(|s| may(s) && (asked.is_empty() || asked.contains(s))).map(ToString::to_string).collect();
    let (name, token) = (ask.subject_name.as_deref().unwrap_or_default(), ask.subject_token.as_deref().unwrap_or_default());
    let plain = |text: &str, most: usize| !text.is_empty() && text.len() <= most && text.bytes().all(|b| b.is_ascii_graphic());
    // A colon in the name would move the line between the name and what belongs to it.
    if scopes.is_empty() || !plain(name, 200) || name.contains(':') || !plain(token, 4000) {
        return Err(refuse(400, "invalid_request", "Send subject_name and subject_token as the other system gave them to the app."));
    }
    count(&app.pool, None, &limits::HAND_OVER_HERE, from).await?;
    let it = Asked { app, site, proof, scopes, device: oauth::device(headers) };
    let on: Vec<(Uuid, String, bool)> =
        sqlx::query_as("SELECT connection_id, address, coalesce(paused_until > now(), false) FROM platform.hand_over WHERE on_since IS NOT NULL AND ($1::uuid IS NULL OR connection_id = $1)")
            .bind(ask.audience.as_deref().and_then(|a| a.parse::<Uuid>().ok()))
            .fetch_all(&app.pool)
            .await?;
    let [(connection, address, paused)] = on.as_slice() else {
        return Err(refuse(400, "invalid_target", "This is not switched on. Where it is on for several systems, name the connection in audience."));
    };
    count(&app.pool, None, &limits::HAND_OVER_NAME, &format!("{connection} {name}")).await?;
    count(&app.pool, None, &limits::HAND_OVER_ALL, &connection.to_string()).await?;
    let Some(asks) = a_link(app, *connection).await? else {
        return Err(it.refused(None, "no club uses the other system for entry any more").await?);
    };
    let here = format!("{connection} {}", network(from));
    if *paused || limits::is_full(&app.pool, &limits::HAND_OVER_WRONG, &here).await? {
        return Err(by_email());
    }
    let said = wire::whose(app, &asks, address, name, token, WITHIN).await;
    let key = match said {
        Ended::Said(SignedIn::As(key)) => {
            known(app, *connection, &here).await?;
            key
        }
        Ended::Said(SignedIn::Nobody) => {
            let why = if unknown(app, &asks, &here).await? {
                "the other system did not know 10 sign-ins in a row from one address, which has to wait now"
            } else {
                "the other system does not know this sign-in"
            };
            return Err(it.refused(None, why).await?);
        }
        // No answer, or none that can be read, says nothing about the sign-in. It counts neither way.
        Ended::Said(SignedIn::Unclear) => return Err(it.refused(None, "the other system did not answer clearly").await?),
        Ended::NotReached(why) | Ended::NotKnown(why) => {
            tracing::warn!(connection = %connection, why, "the other system said nothing about a sign-in");
            return Err(it.refused(None, "the other system did not answer").await?);
        }
    };
    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.target_id FROM platform.import_record r WHERE r.source = $1 AND r.file = 'people' AND r.source_key = $2 AND r.target_id IS NOT NULL
           AND (SELECT count(*) FROM platform.import_record o WHERE o.source = $1 AND o.file = 'people' AND o.target_id = r.target_id) = 1",
    )
    .bind(&asks.source)
    .bind(&key)
    .fetch_all(&app.pool)
    .await?;
    let [person] = people.as_slice() else {
        return Err(it.refused(None, "the import has nobody for this sign-in, or more than one").await?);
    };
    it.sign_in(*connection, *person).await.map(Some)
}

/// Who has one address of the newer kind has very many, and all of them begin the same.
fn network(from: &str) -> String {
    match from.parse() {
        Ok(IpAddr::V6(ip)) => {
            let [a, b, c, d, ..] = ip.segments();
            Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).to_string()
        }
        _ => from.into(),
    }
}

/// The other system knew somebody, so what was counted before begins again.
async fn known(app: &App, connection: Uuid, here: &str) -> Result<()> {
    limits::clear(&app.pool, &limits::HAND_OVER_WRONG, here).await?;
    sqlx::query("UPDATE platform.hand_over SET refused = 0 WHERE connection_id = $1 AND refused > 0").bind(connection).execute(&app.pool).await?;
    Ok(())
}

/// Counts a sign-in that the other system did not know. Ten in a row stop the address they came from for a while, and that is
/// true for the tenth. Very many from several addresses stop this way of signing in, and nothing else: doors have a count of
/// their own. An administrator sees both in the activity, and the second beside the switch.
async fn unknown(app: &App, asks: &Link, here: &str) -> Result<bool> {
    let n = limits::another(&app.pool, &limits::HAND_OVER_WRONG, here).await?;
    // Those that were on their way when the address had to wait say nothing more about anybody else.
    if n > limits::HAND_OVER_WRONG.most {
        return Ok(false);
    }
    let mut tx = app.pool.begin().await?;
    let stopped: Option<bool> = sqlx::query_scalar(
        "UPDATE platform.hand_over h SET refused = CASE WHEN w.n >= $2 THEN 0 ELSE w.n END,
           refused_since = CASE WHEN w.n = 1 THEN now() ELSE h.refused_since END,
           paused_until = CASE WHEN w.n >= $2 THEN now() + make_interval(mins => $3) END
         FROM (SELECT connection_id, CASE WHEN refused > 0 AND refused_since > now() - make_interval(mins => $3) THEN refused + 1 ELSE 1 END AS n
               FROM platform.hand_over WHERE connection_id = $1 FOR UPDATE) w
         WHERE h.connection_id = w.connection_id AND h.on_since IS NOT NULL AND coalesce(h.paused_until <= now(), true) RETURNING h.paused_until IS NOT NULL",
    )
    .bind(asks.connection)
    .bind(REFUSED_IN_A_ROW)
    .bind(PAUSE_MINUTES)
    .fetch_optional(&mut *tx)
    .await?;
    if stopped == Some(true) {
        let after = json!({ "system": asks.connector.about().name, "refused": REFUSED_IN_A_ROW, "minutes": PAUSE_MINUTES });
        audit(&mut tx, &json!({ "kind": "harbor", "name": "Harbor" }), "hand_over.paused", ("connection", asks.connection), None, None, Some(after)).await?;
    }
    tx.commit().await?;
    Ok(n == limits::HAND_OVER_WRONG.most)
}

/// A club that asks the other system at its doors. Any of them will do, since they share the connection.
async fn a_link(app: &App, connection: Uuid) -> Result<Option<Link>> {
    let mut db = app.pool.acquire().await?;
    let club: Option<Uuid> =
        sqlx::query_scalar("SELECT club_id FROM platform.connected WHERE connection_id = $1 AND 'access' = ANY (areas) ORDER BY club_id LIMIT 1")
            .bind(connection)
            .fetch_optional(&mut *db)
            .await?;
    match club {
        Some(club) => link(&mut db, club).await,
        None => Ok(None),
    }
}

impl Asked<'_> {
    /// The other system has said who it is. Whether they may come over is for Harbor to say.
    async fn sign_in(&self, connection: Uuid, person: Uuid) -> Result<Tokens> {
        let mut tx = self.app.pool.begin().await?;
        let no = async |why: &str| -> Result<Tokens> { Err(self.refused(Some(person), why).await?) };
        // One at a time for a person. Whoever blocks or closes the record after this finds the sign-in and ends it.
        let home: Option<Uuid> = sqlx::query_scalar("SELECT home_club_id FROM people.person WHERE id = $1 FOR UPDATE").bind(person).fetch_one(&mut *tx).await?;
        let may: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM people.person p WHERE p.id = $1 AND people.may_sign_in(p))")
            .bind(person)
            .fetch_one(&mut *tx)
            .await?;
        if !may {
            drop(tx);
            return no("they are kept from signing in, or are a child").await;
        }
        let on: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.hand_over WHERE connection_id = $1 AND on_since IS NOT NULL FOR SHARE)")
            .bind(connection)
            .fetch_one(&mut *tx)
            .await?;
        let club = match home.filter(|home| on && self.site.shows(*home).is_ok()) {
            Some(home) => match way(&mut tx, About { club: home, area: "access", person: Some(person), activity: None }).await {
                Ok(Way::There(link)) if link.connection == connection => Some(home),
                Ok(_) | Err(Error::Told(_)) => None,
                Err(broken) => return Err(broken),
            },
            None => None,
        };
        let Some(club) = club else {
            drop(tx);
            return no("the other system does not decide about them").await;
        };
        // Signed in by themselves already, so this is a second phone.
        let others: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM members.session WHERE person_id = $1 AND ended_at IS NULL AND code_used_at IS NOT NULL AND least(expires_at, idle_until) > now() AND ways <> ARRAY[$2])",
        )
        .bind(person)
        .bind(WAY)
        .fetch_one(&mut *tx)
        .await?;
        if others {
            drop(tx);
            return no("they are signed in on another phone").await;
        }
        let before: Option<Before> = sqlx::query_as(
            "SELECT h.session_id, s.app_id, h.key_print, h.renewed_at, s.ended_why,
               s.ended_at IS NOT NULL OR least(s.expires_at, s.idle_until) <= now() AS over
             FROM members.handed_over h JOIN members.session s ON s.id = h.session_id WHERE h.person_id = $1 FOR UPDATE",
        )
        .bind(person)
        .fetch_optional(&mut *tx)
        .await?;
        let session = match before {
            None => self.first(&mut tx, connection, person, club).await?,
            // Nobody ended it but the switch. Both answers were given anew, so this is a new one.
            Some(b) if b.ended_why.as_deref() == Some(SWITCHED_OFF) => self.first(&mut tx, connection, person, club).await?,
            // They signed out themselves, and nobody has signed in by email since. The same phone in the same app may come again.
            Some(b) if b.ended_why.as_deref() == Some(SIGNED_OUT) && b.key_print == self.proof.print && b.app_id == self.site.id => {
                self.first(&mut tx, connection, person, club).await?
            }
            Some(b) if b.ended_why.is_some() => {
                drop(tx);
                return no("the sign-in that came over was ended").await;
            }
            Some(b) if b.key_print != self.proof.print || b.app_id != self.site.id => {
                // A phone whose time is over is not signed in any more, so this one takes its place.
                if b.over {
                    oauth::end_by(&mut tx, b.session_id, "by_member", &self.actor()).await?;
                    self.first(&mut tx, connection, person, club).await?
                } else {
                    drop(tx);
                    return no("they are signed in on another phone").await;
                }
            }
            Some(b) => {
                let age = Utc::now() - b.renewed_at;
                if age > LOST_WITHIN && age < AGAIN_AFTER {
                    return Err(refuse(400, "not_yet", "This phone did it less than a day ago. Use its refresh token."));
                }
                self.again(&mut tx, b.session_id, connection, club).await?;
                b.session_id
            }
        };
        let mut made = oauth::issue(&mut tx, session, &self.scopes, true).await?.0;
        made.issued_token_type = Some("urn:ietf:params:oauth:token-type:access_token".into());
        tx.commit().await?;
        Ok(made)
    }

    /// A new sign-in. The day they first came over stays, since an email that is newer than it has to be checked.
    async fn first(&self, tx: &mut PgConnection, connection: Uuid, person: Uuid, club: Uuid) -> Result<Uuid> {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO members.handed_over (person_id, connection_id, club_id, session_id, key_print) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (person_id) DO UPDATE SET connection_id = excluded.connection_id, club_id = excluded.club_id, session_id = excluded.session_id,
               key_print = excluded.key_print, renewed_at = now()",
        )
        .bind(person)
        .bind(connection)
        .bind(club)
        .bind(id)
        .bind(&self.proof.print)
        .execute(&mut *tx)
        .await?;
        // They proved nothing to Harbor, so whatever asks for that asks them again. The database knows when it ends.
        sqlx::query(
            "INSERT INTO members.session (id, app_id, person_id, email, scopes, device, code_hash, code_expires_at, code_used_at, redirect, challenge, key_print, key_point, ways, proved_at, last_used_at, expires_at)
             VALUES ($1, $2, $3, '', $4, $5, $6, now(), now(), '', '', $7, $8, ARRAY[$9], 'epoch', now(), 'infinity')",
        )
        .bind(id)
        .bind(self.site.id)
        .bind(person)
        .bind(&self.scopes)
        .bind(&self.device)
        .bind(hash(&secret()))
        .bind(&self.proof.print)
        .bind(&self.proof.point)
        .bind(WAY)
        .execute(&mut *tx)
        .await?;
        let after = json!({ "app": self.site.name, "device": self.device, "ways": [WAY], "with_id": self.site.id });
        audit(tx, &self.actor(), "member.signed_in", ("member_session", id), Some(person), None, Some(after)).await?;
        Ok(id)
    }

    /// Another week. Every token from before stops.
    async fn again(&self, tx: &mut PgConnection, session: Uuid, connection: Uuid, club: Uuid) -> Result<()> {
        sqlx::query("UPDATE members.handed_over SET renewed_at = now(), connection_id = $2, club_id = $3 WHERE session_id = $1")
            .bind(session)
            .bind(connection)
            .bind(club)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM members.token WHERE session_id = $1").bind(session).execute(&mut *tx).await?;
        sqlx::query("UPDATE members.session SET expires_at = 'infinity', scopes = $2, device = $3, last_used_at = now() WHERE id = $1")
            .bind(session)
            .bind(&self.scopes)
            .bind(&self.device)
            .execute(&mut *tx)
            .await?;
        Ok(())
    }
}

// ------------------------------------------------------- the same member by email

/// Since which day a phone that came over is signed in for one of these people, for the email with the code.
pub async fn since(db: &mut PgConnection, people: &[Uuid]) -> Result<Option<NaiveDate>> {
    Ok(sqlx::query_scalar(
        "SELECT min((s.created_at AT TIME ZONE k.time_zone)::date) FROM members.handed_over h JOIN members.session s ON s.id = h.session_id JOIN platform.club k ON k.id = h.club_id
         WHERE h.person_id = ANY ($1) AND s.ended_at IS NULL AND least(s.expires_at, s.idle_until) > now()",
    )
    .bind(people)
    .fetch_one(db)
    .await?)
}

/// Somebody signs in by themselves while a phone that came over is signed in as them. That phone goes out. False when the
/// email is newer than that phone, or changed a short time ago: then the desk has to look who it is. A phone whose time is over
/// stands in nobody's way, and it does not come back by itself either.
pub async fn settle(tx: &mut PgConnection, person: Uuid, email: &str, actor: &Value) -> Result<bool> {
    let row: Option<(Uuid, bool, bool)> = sqlx::query_as(
        "SELECT h.session_id, s.ended_at IS NOT NULL OR least(s.expires_at, s.idle_until) <= now(),
           EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = h.person_id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = $2 AND c.created_at < h.made_at)
           AND NOT EXISTS (SELECT 1 FROM members.email_change e WHERE e.person_id = h.person_id AND (e.made_at > now() - interval '30 days' OR (e.email = $2 AND e.made_at > h.made_at)))
         FROM members.handed_over h JOIN members.session s ON s.id = h.session_id WHERE h.person_id = $1 AND (s.ended_at IS NULL OR s.ended_why = ANY ($3)) FOR UPDATE OF h",
    )
    .bind(person)
    .bind(email)
    .bind([SWITCHED_OFF, SIGNED_OUT].as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((session, over, known)) = row else { return Ok(true) };
    if !known && !over {
        return Ok(false);
    }
    oauth::end_by(tx, session, "by_member", actor).await?;
    Ok(true)
}

// ------------------------------------------------------------------ the switch

/// Whether members who are signed in to the club's app with the current system can come over to Harbor by themselves.
#[derive(Serialize, FromRow, ToSchema)]
pub struct HandOver {
    pub connection_id: Uuid,
    /// The plain name of the current system.
    #[sqlx(skip)]
    pub system: String,
    #[serde(skip)]
    connector: String,
    #[serde(skip)]
    settings: sqlx::types::Json<Settings>,
    /// The hosts where that system can be asked as a member. No other is taken.
    #[sqlx(skip)]
    #[schema(example = json!(["members.example.com"]))]
    pub hosts: Vec<String>,
    /// Where the members' app asks that system.
    #[schema(example = "https://members.example.com")]
    pub address: Option<String>,
    /// Since when it is on. Empty while it is off.
    pub on_since: Option<DateTime<Utc>>,
    /// Until when nobody comes over, because that system did not know many sign-ins in a row. Members sign in by email then.
    pub paused_until: Option<DateTime<Utc>>,
    /// Phones that are signed in by it now.
    pub signed_in: i64,
    /// Send it in `If-Match` to change this. 0 before the first time.
    pub version: i32,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct HandOverFields {
    /// Scheme and host, with nothing after them. A member's sign-in is shown to this address and to no other.
    #[schema(example = "https://members.example.com")]
    pub address: String,
    /// Switching it off signs out every phone that came over.
    pub on: bool,
}

const ROWS: &str = "SELECT a.id AS connection_id, a.connector, a.settings, h.address, h.on_since, CASE WHEN h.on_since IS NOT NULL AND h.paused_until > now() THEN h.paused_until END AS paused_until, coalesce(h.version, 0) AS version,
    (SELECT count(*) FROM members.handed_over o JOIN members.session s ON s.id = o.session_id WHERE o.connection_id = a.id AND s.ended_at IS NULL AND s.expires_at > now()) AS signed_in
  FROM platform.app_connection a LEFT JOIN platform.hand_over h ON h.connection_id = a.id";

/// Only systems whose members' app Harbor knows how to ask.
fn named(mut row: HandOver) -> Option<HandOver> {
    let it = find(&row.connector)?;
    let about = it.about();
    row.system = about.name.into();
    row.hosts = it.members_hosts(&row.settings);
    (!about.members.is_empty() && about.codes_begin.is_some()).then_some(row)
}

/// The systems whose members can come over, and whether that is on.
#[utoipa::path(get, path = "/v1/member-sign-in/hand-over", operation_id = "listHandOvers", tag = "Developers", responses((status = 200, body = [HandOver])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<HandOver>>> {
    caller.need("settings.manage")?;
    let rows: Vec<HandOver> = sqlx::query_as(crate::db::fixed(format!("{ROWS} ORDER BY a.id"))).fetch_all(&app.pool).await?;
    Ok(Json(rows.into_iter().filter_map(named).collect()))
}

async fn one(db: &mut PgConnection, connection: Uuid) -> Result<HandOver> {
    let row: Option<HandOver> = sqlx::query_as(crate::db::fixed(format!("{ROWS} WHERE a.id = $1"))).bind(connection).fetch_optional(db).await?;
    row.and_then(named).ok_or_else(|| Error::not_found("connection"))
}

/// Let members of the current system come over to Harbor by themselves, or stop it. It works while that system decides who comes in.
#[utoipa::path(put, path = "/v1/member-sign-in/hand-over/{connection}", operation_id = "saveHandOver", tag = "Developers",
    params(("connection" = Uuid, Path), ("If-Match" = String, Header)), request_body = HandOverFields,
    responses((status = 200, body = HandOver), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(connection): Path<Uuid>, headers: HeaderMap, body: Sent<HandOverFields>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    if !caller.is_administrator() {
        return Err(Error::forbidden("Only an administrator can do this."));
    }
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let address = body.address.trim().trim_end_matches('/').to_ascii_lowercase();
    let Some(host) = member_host(&address).filter(|_| address.len() <= 260) else {
        return Err(Error::invalid("address", "Write it like https://members.example.com, with nothing after the host."));
    };
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/member-sign-in/hand-over/{connection}"));
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM platform.app_connection WHERE id = $1 FOR UPDATE").bind(connection).execute(&mut **tx).await?;
    let before = one(tx, connection).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    // It can always be switched off, also when the system has moved.
    if !before.hosts.contains(&host) && (body.on || before.address.as_ref() != Some(&address)) {
        let own: Vec<String> = before.hosts.iter().map(|h| format!("https://{h}")).collect();
        let text = if own.is_empty() {
            format!("Save the settings of the connection to {} first.", before.system)
        } else {
            format!("Members of {} sign in at {}. Harbor shows their sign-in to no other address.", before.system, own.join(" or "))
        };
        return Err(Error::invalid("address", &text));
    }
    if body.on && before.on_since.is_none() {
        let asked: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.connected WHERE connection_id = $1 AND 'access' = ANY (areas))")
            .bind(connection)
            .fetch_one(&mut **tx)
            .await?;
        if !asked {
            return Err(Error::conflict("Connect entry for a club first. Members come over only while the other system decides who comes in."));
        }
    }
    sqlx::query(
        "INSERT INTO platform.hand_over AS h (connection_id, address, on_since) VALUES ($1, $2, CASE WHEN $3 THEN now() END)
         ON CONFLICT (connection_id) DO UPDATE SET address = excluded.address, on_since = CASE WHEN $3 THEN coalesce(h.on_since, now()) END,
           refused = CASE WHEN h.on_since IS NULL THEN 0 ELSE h.refused END, paused_until = CASE WHEN h.on_since IS NOT NULL THEN h.paused_until END,
           version = h.version + 1, updated_at = now()",
    )
    .bind(connection)
    .bind(&address)
    .bind(body.on)
    .execute(&mut **tx)
    .await?;
    let after = one(tx, connection).await?;
    let what = match (before.on_since.is_some(), body.on) {
        (false, true) => "hand_over.switched_on",
        (true, false) => "hand_over.switched_off",
        _ => "hand_over.changed",
    };
    let kept = |h: &HandOver| json!({ "system": h.system, "address": h.address, "on": h.on_since.is_some(), "signed_in": h.signed_in });
    audit(tx, &caller.actor(), what, ("connection", connection), None, Some(kept(&before)), Some(kept(&after))).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}
