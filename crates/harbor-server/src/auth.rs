//! Who is calling, and what they may do. How a person comes in is in `signin`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, header};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::app::App;
use crate::error::{Error, Result};
use crate::history::refused::Sender;
use crate::signin;

/// Everything a role or a key can be allowed to do.
pub const PERMISSIONS: &[&str] = &[
    "people.read",
    "people.write",
    "imports.run",
    "imports.deliver",
    "export.read",
    "audit.read",
    "reports.read",
    "staff.manage",
    "settings.manage",
    "content.read",
    "content.write",
    "content.publish",
    "memberships.read",
    "memberships.sell",
    "memberships.write",
    "memberships.except",
    "accounts.read",
    "billing.read",
    "billing.books",
    "billing.write",
    "billing.refund",
    "schedule.own",
    "schedule.away",
    "schedule.read",
    "schedule.write",
    "bookings.write",
    "desk.use",
    "access.manage",
    "documents.read",
    "documents.write",
    "health.read",
    "messages.send",
    "webhooks.manage",
];
/// What somebody has to see to use a permission. Saving a role adds it, and nothing adds it to a key.
pub const SEEN_WITH: &[(&str, &[&str])] = &[
    ("people.write", &["people.read"]),
    ("memberships.sell", &["memberships.read"]),
    ("memberships.write", &["memberships.read"]),
    ("memberships.except", &["memberships.read"]),
    // What one member owes, and not the billing of the whole club.
    ("billing.write", &["accounts.read"]),
    ("billing.refund", &["billing.read", "accounts.read"]),
    ("schedule.write", &["schedule.read"]),
    ("bookings.write", &["schedule.read"]),
    ("content.write", &["content.read"]),
    ("content.publish", &["content.read"]),
    ("documents.write", &["documents.read"]),
];
/// What no key can be given: it lets somebody do only what a person has to answer for, or is about their own classes.
pub const NEVER_FOR_A_KEY: &[&str] = &["memberships.sell", "memberships.write", "memberships.except", "billing.refund", "schedule.own", "schedule.away"];
/// What a program should have only when it needs it: it reaches far, reads what is private, or lets somebody in.
pub const SENSITIVE: &[&str] = &[
    "people.write",
    "content.publish",
    "reports.read",
    "accounts.read",
    "billing.read",
    "billing.books",
    "billing.write",
    "access.manage",
    "imports.run",
    "imports.deliver",
    "export.read",
    "staff.manage",
    "settings.manage",
    "health.read",
    "messages.send",
    "webhooks.manage",
];
/// What a key can keep for good, because it only reads what is not sensitive. Whatever is not here needs a last day.
pub const WITHOUT_A_LAST_DAY: &[&str] = &["people.read", "content.read", "memberships.read", "schedule.read", "documents.read", "audit.read"];
/// How long a key that needs a last day works at most: a year, also a leap year.
pub const KEY_LASTS: Duration = Duration::days(366);
/// How long after proving who they are someone can do the most serious things.
pub const PROOF_LASTS: Duration = Duration::minutes(10);
/// A header another site's page cannot send, asked for on every change made with a session.
pub const SAME_SITE_HEADER: &str = "x-harbor-request";

/// Where something may be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Everywhere,
    At(BTreeSet<Uuid>),
}

/// What a person or a key may do, and where.
#[derive(Debug, Clone, Default)]
pub struct Access {
    held: BTreeMap<String, Reach>,
    /// Holds a role that can do everything, at every club.
    everything: bool,
    /// Roles that count only for someone who came in with the company directory, which this person did not.
    waiting: Vec<Held>,
    /// Was let in to help, and may only read.
    helps: bool,
}

impl Access {
    fn add(&mut self, permission: &str, clubs: Option<&[Uuid]>) {
        match (self.held.get_mut(permission), clubs) {
            (Some(Reach::Everywhere), _) => {}
            (Some(Reach::At(at)), Some(clubs)) => at.extend(clubs),
            (_, None) => drop(self.held.insert(permission.into(), Reach::Everywhere)),
            (None, Some(clubs)) => drop(self.held.insert(permission.into(), Reach::At(clubs.iter().copied().collect()))),
        }
        // Whoever sees the billing of a whole club sees it of each member there.
        if permission == "billing.read" {
            self.add("accounts.read", clubs);
        }
    }

    fn role(&mut self, everything: bool, permissions: &[String], clubs: Option<&[Uuid]>) {
        // A role at no club gives nothing. Its permissions would otherwise count as held at some club.
        if clubs.is_some_and(<[Uuid]>::is_empty) {
            return;
        }
        self.everything |= everything && clubs.is_none();
        if everything {
            PERMISSIONS.iter().for_each(|p| self.add(p, clubs));
        }
        permissions.iter().for_each(|p| self.add(p, clubs));
    }

    fn holds(&self, permission: &str, clubs: Option<&[Uuid]>) -> bool {
        match (self.held.get(permission), clubs) {
            (Some(Reach::Everywhere), _) => true,
            (Some(Reach::At(at)), Some(clubs)) => !clubs.is_empty() && clubs.iter().all(|c| at.contains(c)),
            _ => false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// What the emergency administrator holds. `sign_in_rule` says how little of it can be used.
    fn emergency() -> Self {
        let mut access = Self { everything: true, ..Self::default() };
        ["settings.manage", "staff.manage", "audit.read"].iter().for_each(|p| access.add(p, None));
        access
    }

    /// The names of roles that wait for a sign in with the company directory.
    pub fn waiting(&self) -> Vec<String> {
        self.waiting.iter().map(|h| h.role.clone()).collect()
    }

    /// Each permission with its clubs. None is every club.
    pub fn list(&self) -> BTreeMap<String, Option<Vec<Uuid>>> {
        let clubs = |r: &Reach| match r {
            Reach::Everywhere => None,
            Reach::At(at) => Some(at.iter().copied().collect()),
        };
        self.held.iter().map(|(p, r)| (p.clone(), clubs(r))).collect()
    }
}

/// How the person of a session came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    /// With a company directory that is on.
    Directory,
    /// With a password or a link.
    Otherwise,
    /// With a password, as the emergency administrator.
    Emergency,
}

/// A member of staff with an open session, or a program with a secret key. Nothing else ever becomes
/// one: members of the club and what they carry have a type of their own.
#[derive(Debug, Clone)]
pub enum Caller {
    Staff {
        id: Uuid,
        name: String,
        email: String,
        session: Uuid,
        /// When they last showed who they are. None when the way they came in did not say.
        proved_at: Option<DateTime<Utc>>,
        came: Came,
        access: Arc<Access>,
    },
    /// `made_by` is the person who made the key.
    Key { id: Uuid, name: String, made_by: Option<Value>, access: Arc<Access> },
}

impl Caller {
    pub fn access(&self) -> &Access {
        match self {
            Caller::Staff { access, .. } | Caller::Key { access, .. } => access,
        }
    }

    /// How this person came in. Nothing for a key.
    pub fn came(&self) -> Option<Came> {
        match self {
            Caller::Staff { came, .. } => Some(*came),
            Caller::Key { .. } => None,
        }
    }

    pub fn in_an_emergency(&self) -> bool {
        self.came() == Some(Came::Emergency)
    }

    /// Whether this caller may do everything, at every club.
    pub fn is_administrator(&self) -> bool {
        self.access().everything
    }

    fn refused(&self, permission: &str) -> Error {
        let waits = self.access().waiting.iter().find(|h| h.everything || h.permissions.iter().any(|p| p == permission));
        if let (Some(role), false) = (waits, self.access().held.contains_key(permission)) {
            return Error::because(403, "directory_needed", format!("Your role {} counts only when you sign in with the company directory.", role.role));
        }
        match self {
            Caller::Key { .. } => Error::forbidden(format!("This key does not have the permission {permission} for this.")),
            Caller::Staff { access, .. } if access.held.contains_key(permission) => {
                Error::forbidden("Your role lets you do this only at some clubs, and this reaches further. Ask someone who runs all of them.")
            }
            Caller::Staff { .. } => Error::forbidden("Your role does not include this. Ask an administrator if you need it."),
        }
    }

    /// For what reaches every club. Someone who holds the permission at some clubs only is refused:
    /// use `need_at` for something that belongs to one club, and `clubs` to filter a list.
    pub fn need(&self, permission: &str) -> Result<()> {
        if self.access().holds(permission, None) { Ok(()) } else { Err(self.refused(permission)) }
    }

    /// Any of these, at some club at least. A first look, before it is known which club it is about.
    pub fn need_any(&self, permissions: &[&str]) -> Result<()> {
        if permissions.iter().any(|p| self.access().held.contains_key(*p)) { Ok(()) } else { Err(self.refused(permissions.first().unwrap_or(&""))) }
    }

    /// The same as `need`, for something that belongs to one club.
    pub fn need_at(&self, permission: &str, club: Uuid) -> Result<()> {
        if self.access().holds(permission, Some(&[club])) { Ok(()) } else { Err(self.refused(permission)) }
    }

    /// The same for a record that was read by its id. Someone who may not do it at its club gets the answer for
    /// a record that is not there, so nobody learns which ids exist. `what` is the word the search for it uses.
    pub fn need_of(&self, permission: &str, club: Uuid, what: &str) -> Result<()> {
        self.need_at(permission, club).map_err(|_| Error::not_found(what))
    }

    /// The clubs this caller may do it in. None is every club.
    pub fn clubs(&self, permission: &str) -> Result<Option<Vec<Uuid>>> {
        match self.access().held.get(permission) {
            Some(Reach::Everywhere) => Ok(None),
            Some(Reach::At(at)) => Ok(Some(at.iter().copied().collect())),
            None => Err(self.refused(permission)),
        }
    }

    /// The clubs this caller may do any of these in. None is every club.
    pub fn clubs_of(&self, permissions: &[&str]) -> Result<Option<Vec<Uuid>>> {
        self.need_any(permissions)?;
        let mut all = BTreeSet::new();
        for reach in permissions.iter().filter_map(|p| self.access().held.get(*p)) {
            match reach {
                Reach::Everywhere => return Ok(None),
                Reach::At(at) => all.extend(at),
            }
        }
        Ok(Some(all.into_iter().collect()))
    }

    /// The clubs this caller may do something in, and none at all when they may not do it anywhere. For a part of an answer
    /// that is left out without refusing the rest.
    pub fn clubs_or_none(&self, permission: &str) -> Option<Vec<Uuid>> {
        self.clubs(permission).unwrap_or_else(|_| Some(vec![]))
    }

    /// The clubs this caller may do anything at all in. None is every club.
    pub fn any_clubs(&self) -> Option<Vec<Uuid>> {
        let mut all = BTreeSet::new();
        for reach in self.access().held.values() {
            match reach {
                Reach::Everywhere => return None,
                Reach::At(at) => all.extend(at),
            }
        }
        Some(all.into_iter().collect())
    }

    /// Nobody hands out what they do not hold themselves, at every club they hand it out for.
    pub fn may_give(&self, everything: bool, permissions: &[String], clubs: Option<&[Uuid]>) -> Result<()> {
        let access = self.access();
        if access.everything || (!everything && permissions.iter().all(|p| access.holds(p, clubs))) {
            return Ok(());
        }
        Err(Error::forbidden("This would give more than you may do yourself. Ask someone who has all of it."))
    }

    /// Staff, for what a key may never do: decide who comes in, take money from somebody or change what they owe.
    pub fn person(&self) -> Result<Uuid> {
        match self {
            Caller::Staff { id, .. } => Ok(*id),
            Caller::Key { .. } => Err(Error::forbidden("Only a person who signed in can do this. A key cannot.")),
        }
    }

    /// For taking everything out. `export.read` alone is for the lists of the clubs somebody works at, so a person needs
    /// `settings.manage` as well. A key has it only to take everything out.
    pub fn may_take_all(&self) -> Result<()> {
        self.need("export.read")?;
        if matches!(self, Caller::Key { .. }) { Ok(()) } else { self.need("settings.manage") }
    }

    /// Refuses whoever was let in to help. They look, and change nothing, whatever permission a change asks for.
    pub fn may_change(&self) -> Result<()> {
        if self.access().helps { Err(Error::forbidden("Whoever is let in to help can look and change nothing.")) } else { Ok(()) }
    }

    /// Whether a program asks, where it depends on what it asks for.
    pub fn is_key(&self) -> bool {
        matches!(self, Caller::Key { .. })
    }

    /// For what a program may never do with money, such as starting a billing run: somebody who proved who they are a moment ago.
    pub fn proved_person(&self) -> Result<()> {
        self.person()?;
        self.just_proved()
    }

    /// What billing a whole club takes, such as a run, a payout or a deposit: a person sees all of it too. A key was given
    /// each of its permissions by hand.
    pub fn bills_a_club(&self) -> &'static [&'static str] {
        if matches!(self, Caller::Key { .. }) { &["billing.write"] } else { &["billing.write", "billing.read"] }
    }

    /// For going against the rules of the club, which a person decides each time.
    pub fn may_except(&self, club: Uuid) -> Result<()> {
        self.person()?;
        self.need_at("memberships.except", club)
            .map_err(|_| Error::forbidden("This goes against the terms. Ask someone whose role lets them make exceptions to the rules."))
    }

    /// For the most serious actions: they proved who they are a moment ago. A key has nothing to prove, so where one must
    /// never do it, ask `proved_person`.
    pub fn just_proved(&self) -> Result<()> {
        match self {
            Caller::Staff { proved_at, .. } if proved_at.is_none_or(|at| at < Utc::now() - PROOF_LASTS) => {
                Err(Error::because(403, "prove_again", "Sign in once more to do this. It keeps someone at an open screen from doing it in your name."))
            }
            _ => Ok(()),
        }
    }

    pub fn actor(&self) -> Value {
        match self {
            Caller::Staff { id, name, .. } => json!({ "kind": "staff", "id": id, "name": name }),
            Caller::Key { id, name, made_by, .. } => {
                let by = made_by.as_ref().map(|b| json!({ "id": b["id"], "name": b["name"] }));
                json!({ "kind": "key", "id": id, "name": name, "made_by": by })
            }
        }
    }

    pub fn id(&self) -> Uuid {
        match self {
            Caller::Staff { id, .. } | Caller::Key { id, .. } => *id,
        }
    }
}

/// The clubs in both. None is every club.
pub fn overlap(a: Option<Vec<Uuid>>, b: Option<Vec<Uuid>>) -> Option<Vec<Uuid>> {
    match (a, b) {
        (None, one) | (one, None) => one,
        (Some(a), Some(b)) => Some(a.into_iter().filter(|c| b.contains(c)).collect()),
    }
}

/// Who stands behind what was done: the person, or whoever made the key that did it.
pub fn behind(actor: &Value) -> &Value {
    if actor["kind"] == "key" { &actor["made_by"]["id"] } else { &actor["id"] }
}

pub fn secret() -> String {
    let bytes: [u8; 32] = rand::random();
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// The session, and the browser on its way to a sign-in page and back.
#[derive(Clone, Copy)]
pub enum Cookie {
    Session,
    Door,
}

impl Cookie {
    fn name(self, secure: bool) -> &'static str {
        // The prefix makes a browser refuse the cookie unless it is secure and for this host only.
        match (self, secure) {
            (Cookie::Session, true) => "__Host-harbor",
            (Cookie::Session, false) => "harbor",
            (Cookie::Door, true) => "__Host-harbor-door",
            (Cookie::Door, false) => "harbor-door",
        }
    }

    pub fn read(self, app: &App, headers: &HeaderMap) -> Option<String> {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('='))
            .find(|(name, _)| *name == self.name(app.secure_cookie))
            .map(|(_, value)| value.to_string())
    }

    pub fn set(self, app: &App, value: &str, seconds: i64) -> Result<HeaderValue> {
        let secure = if app.secure_cookie { "; Secure" } else { "" };
        HeaderValue::from_str(&format!("{}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={seconds}{secure}", self.name(app.secure_cookie)))
            .map_err(|e| Error::Broken(e.into()))
    }
}

/// Every change made with a cookie has to come from Harbor's own page.
pub fn same_site(method: &Method, headers: &HeaderMap) -> Result<()> {
    if !method.is_safe() && !headers.contains_key(SAME_SITE_HEADER) {
        return Err(Error::forbidden("Changes made with a session need the X-Harbor-Request header."));
    }
    Ok(())
}

#[derive(FromRow)]
struct KeyRow {
    id: Uuid,
    name: String,
    permissions: Vec<String>,
    clubs: Option<Vec<Uuid>>,
    made_by: Option<Value>,
    /// Whether it is time to write down that it was used.
    note: bool,
}

pub async fn identify(app: &App, method: &Method, headers: &HeaderMap) -> Result<Caller> {
    if let Some(key) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        let mut db = app.pool.acquire().await.map_err(Error::no_connection)?;
        let row: Option<KeyRow> = sqlx::query_as(
            "SELECT id, name, permissions, clubs, made_by, last_used_at IS NULL OR last_used_at < now() - interval '1 minute' AS note FROM platform.api_key
             WHERE key_hash = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(hash(key))
        .fetch_optional(&mut *db)
        .await?;
        let KeyRow { id, name, permissions, clubs, made_by, note } = row.ok_or_else(Error::signed_out)?;
        if note {
            sqlx::query("UPDATE platform.api_key SET last_used_at = now() WHERE id = $1").bind(id).execute(&mut *db).await?;
        }
        let mut access = Access::default();
        access.role(false, &permissions, clubs.as_deref());
        return Ok(Caller::Key { id, name, made_by, access: access.into() });
    }
    let token = Cookie::Session.read(app, headers).ok_or_else(Error::signed_out)?;
    same_site(method, headers)?;
    let live = signin::live(app, &token).await?;
    signin::seen(app, live.id, headers).await?;
    let access = access_of(&mut *app.pool.acquire().await?, live.staff, live.identity, live.came).await?;
    Ok(Caller::Staff {
        id: live.staff,
        name: live.name,
        email: live.email,
        session: live.id,
        proved_at: live.proved_at,
        came: live.came,
        access: access.into(),
    })
}

#[derive(Debug, Clone, FromRow)]
struct Held {
    role: String,
    everything: bool,
    permissions: Vec<String>,
    clubs: Option<Vec<Uuid>>,
    waits: bool,
    helps: bool,
}

/// What someone may do. Groups count only from the directory they signed in with this time, and a role that needs
/// a directory only for someone who came in with one.
pub async fn access_of(db: &mut PgConnection, staff: Uuid, identity: Option<Uuid>, came: Came) -> Result<Access> {
    if came == Came::Emergency {
        return Ok(Access::emergency());
    }
    let held: Vec<Held> = sqlx::query_as(
        "SELECT r.name AS role, r.everything, r.permissions, h.clubs, r.needs_directory AND NOT $3 AS waits, false AS helps
         FROM platform.staff_role h JOIN platform.role r ON r.id = h.role_id WHERE h.staff_user_id = $1 AND (h.identity_id IS NULL OR h.identity_id = $2)
         UNION ALL
         SELECT '', false, permissions, NULL, false, true FROM platform.help_grant WHERE staff_user_id = $1 AND ended_at IS NULL AND until > now()",
    )
    .bind(staff)
    .bind(identity)
    .bind(came == Came::Directory)
    .fetch_all(db)
    .await?;
    let mut access = Access::default();
    let (waiting, held): (Vec<Held>, Vec<Held>) = held.into_iter().partition(|h| h.waits);
    held.iter().for_each(|h| access.role(h.everything, &h.permissions, h.clubs.as_deref()));
    access.helps = held.iter().any(|h| h.helps);
    access.waiting = waiting;
    Ok(access)
}

/// Somebody as they are now, for work that goes on without them. Nothing when they could no longer come in the way they did.
/// They proved nothing lately.
pub async fn away(db: &mut PgConnection, staff: Uuid, identity: Option<Uuid>) -> Result<Option<Caller>> {
    let known: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT u.name, u.email, p.id IS NOT NULL FROM platform.staff_user u CROSS JOIN platform.sign_in_setting c
         LEFT JOIN platform.staff_identity i ON i.id = $2 AND i.staff_user_id = u.id LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id
         WHERE u.id = $1 AND u.disabled_at IS NULL AND (p.id IS NULL OR p.on_at IS NOT NULL) AND (NOT c.directory_only OR u.support OR p.id IS NOT NULL)",
    )
    .bind(staff)
    .bind(identity)
    .fetch_optional(&mut *db)
    .await?;
    let Some((name, email, directory)) = known else { return Ok(None) };
    let came = if directory { Came::Directory } else { Came::Otherwise };
    let access = access_of(db, staff, identity, came).await?;
    Ok(Some(Caller::Staff { id: staff, name, email, session: Uuid::nil(), proved_at: None, came, access: access.into() }))
}

/// Anyone who signed in, also without a role. Only for what is about themselves.
pub struct Someone(pub Caller);

impl FromRequestParts<App> for Someone {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let caller = identify(app, &parts.method, &parts.headers).await?;
        if let Some(sender) = parts.extensions.get::<Sender>() {
            sender.is(&caller);
        }
        if caller.in_an_emergency() {
            crate::sign_in_rule::within_emergency(parts)?;
        }
        Ok(Someone(caller))
    }
}

impl FromRequestParts<App> for Caller {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let Someone(caller) = Someone::from_request_parts(parts, app).await?;
        // Nobody without a role gets as far as a handler, whatever that handler checks.
        if caller.access().is_empty() {
            if let Some(role) = caller.access().waiting.first() {
                return Err(Error::because(
                    403,
                    "directory_needed",
                    format!("Your role {} counts only when you sign in with the company directory.", role.role),
                ));
            }
            return Err(Error::because(403, "no_role", "Nobody has given you a role in Harbor yet. Ask an administrator."));
        }
        Ok(caller)
    }
}

/// The staff member with this email, made if there is none.
pub async fn ensure_staff(db: &mut PgConnection, email: &str, name: &str) -> Result<Uuid> {
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO platform.staff_user (id, email, name) VALUES ($1, $2, $3)
         ON CONFLICT (lower(email)) DO UPDATE SET updated_at = now() RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(email.trim())
    .bind(name)
    .fetch_one(db)
    .await?;
    Ok(id)
}

/// The lock everything about administrators is changed under. The database takes the same one.
pub async fn hold_administrators(db: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(4611001)").execute(db).await?;
    Ok(())
}

/// The lock clubs move between regions under, taken after the one above. Whoever gives a role over a region shares it, so that
/// no club comes in between their right being checked and the role being given.
pub async fn hold_regions(db: &mut PgConnection, alone: bool) -> Result<()> {
    sqlx::query(if alone { "SELECT pg_advisory_xact_lock(4611002)" } else { "SELECT pg_advisory_xact_lock_shared(4611002)" }).execute(db).await?;
    Ok(())
}

/// Tells the database that this program shows roles over a region, before it changes any roles. An older one does not, and
/// the database then takes those roles away with the change.
pub async fn knows_regions(db: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT set_config('harbor.regions', 'known', true)").execute(db).await?;
    Ok(())
}

/// Makes this person an administrator when there is none at all. Says whether it did.
pub async fn first_administrator(db: &mut PgConnection, staff: Uuid) -> Result<bool> {
    hold_administrators(db).await?;
    let made = sqlx::query(
        "INSERT INTO platform.role_grant (staff_user_id, role_id) SELECT $1, id FROM platform.role
         WHERE everything AND NOT EXISTS (SELECT 1 FROM platform.administrator) ORDER BY created_at, id LIMIT 1 ON CONFLICT DO NOTHING",
    )
    .bind(staff)
    .execute(&mut *db)
    .await?
    .rows_affected();
    if made > 0 {
        let actor = json!({ "kind": "harbor", "name": "Harbor" });
        crate::change::audit(db, &actor, "staff.first_administrator", ("staff_user", staff), None, None, None).await?;
    }
    Ok(made > 0)
}

/// Makes a link code that signs this person in once. The first person becomes the administrator.
pub async fn sign_in_link(pool: &PgPool, email: &str, name: &str) -> Result<(String, DateTime<Utc>)> {
    let mut tx = pool.begin().await?;
    let staff = ensure_staff(&mut tx, email, name).await?;
    first_administrator(&mut tx, staff).await?;
    let token = secret();
    let expires = Utc::now() + Duration::minutes(15);
    sqlx::query("INSERT INTO platform.sign_in_link (token_hash, staff_user_id, expires_at) VALUES ($1, $2, $3)")
        .bind(hash(&token))
        .bind(staff)
        .bind(expires)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((token, expires))
}

/// Refuses a name that is not on the list.
pub fn known(permissions: &[String]) -> Result<()> {
    match permissions.iter().find(|p| !PERMISSIONS.contains(&p.as_str())) {
        Some(bad) => Err(Error::invalid("permissions", format!("{bad} is not a permission. Use any of {}.", PERMISSIONS.join(", ")))),
        None => Ok(()),
    }
}

/// What has to be seen with a permission. Nothing for most.
pub fn seen_with(permission: &str) -> &'static [&'static str] {
    SEEN_WITH.iter().find(|(p, _)| *p == permission).map_or(&[], |(_, reads)| reads)
}

/// The same for a key. A person who sets up desks sees them and what they sell, and a key does not without this.
pub fn key_seen_with(permission: &str) -> &'static [&'static str] {
    if permission == "access.manage" { &["desk.use"] } else { seen_with(permission) }
}

/// Whether a key can be given these, for this long.
pub fn fit_for_a_key(permissions: &[String], expires: Option<DateTime<Utc>>) -> Result<()> {
    known(permissions)?;
    if let Some(p) = permissions.iter().find(|p| NEVER_FOR_A_KEY.contains(&p.as_str())) {
        return Err(Error::invalid("permissions", format!("A key cannot be given {p}. Only a person who signed in can do that.")));
    }
    if permissions.iter().any(|p| needs_a_last_day(p)) && expires.is_none_or(|e| e > Utc::now() + KEY_LASTS) {
        return Err(Error::invalid("expires_at", "A key that can change something or see something sensitive needs a last day, at most one year from now."));
    }
    Ok(())
}

pub fn needs_a_last_day(permission: &str) -> bool {
    SENSITIVE.contains(&permission) || !WITHOUT_A_LAST_DAY.contains(&permission)
}

/// Until when a key works that nobody chose a last day for.
pub fn a_year_if_needed(permissions: &[String]) -> Option<DateTime<Utc>> {
    permissions.iter().any(|p| needs_a_last_day(p)).then(|| Utc::now() + Duration::days(365))
}

/// A new key, and its id. Only its fingerprint is kept.
pub async fn make_key(
    db: &mut PgConnection,
    name: &str,
    permissions: &[String],
    clubs: Option<&[Uuid]>,
    expires: Option<DateTime<Utc>>,
    by: &Value,
) -> Result<(Uuid, String)> {
    fit_for_a_key(permissions, expires)?;
    let (id, key) = (Uuid::now_v7(), format!("hbr_{}", secret()));
    sqlx::query(
        "INSERT INTO platform.api_key (id, name, key_prefix, key_hash, permissions, clubs, expires_at, made_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(name)
    .bind(&key[..8])
    .bind(hash(&key))
    .bind(permissions)
    .bind(clubs)
    .bind(expires)
    .bind(by)
    .execute(db)
    .await?;
    Ok((id, key))
}

/// A key for every club, from the command line. One that can change something or see something sensitive works for a year.
pub async fn create_key(pool: &PgPool, name: &str, permissions: &[String]) -> Result<String> {
    let by = json!({ "kind": "command", "name": "Command line" });
    Ok(make_key(&mut *pool.acquire().await?, name, permissions, None, a_year_if_needed(permissions), &by).await?.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staff(access: Access) -> Caller {
        Caller::Staff {
            id: Uuid::nil(),
            name: String::new(),
            email: String::new(),
            session: Uuid::nil(),
            proved_at: Some(Utc::now()),
            came: Came::Otherwise,
            access: access.into(),
        }
    }

    #[test]
    fn a_role_at_one_club_reaches_that_club_and_no_further() {
        let (north, south) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut access = Access::default();
        access.role(false, &["people.read".into()], Some(&[north]));
        access.role(false, &["audit.read".into()], None);
        let caller = staff(access);
        assert!(caller.need_at("people.read", north).is_ok());
        assert!(caller.need_at("people.read", south).is_err());
        assert!(caller.need("people.read").is_err());
        assert_eq!(caller.clubs("people.read").unwrap(), Some(vec![north]));
        assert_eq!(caller.clubs("audit.read").unwrap(), None);
        assert!(caller.clubs("people.write").is_err());
        assert!(caller.may_give(false, &["people.read".into()], Some(&[north])).is_ok());
        assert!(caller.may_give(false, &["people.read".into()], Some(&[north, south])).is_err());
        assert!(caller.may_give(false, &["people.read".into()], None).is_err());
        assert!(caller.may_give(true, &[], Some(&[north])).is_err());
    }

    #[test]
    fn a_role_at_no_club_gives_nothing() {
        let mut access = Access::default();
        access.role(false, &["people.read".into()], Some(&[]));
        access.role(true, &[], Some(&[]));
        assert!(access.is_empty());
        let caller = staff(access);
        assert!(caller.need_any(&["people.read", "audit.read"]).is_err());
        assert!(caller.clubs("people.read").is_err());
        assert_eq!(caller.any_clubs(), Some(vec![]));
    }

    #[test]
    fn holding_something_at_one_club_is_not_holding_it_for_no_club() {
        let mut access = Access::default();
        access.role(false, &["people.read".into()], Some(&[Uuid::from_u128(1)]));
        let caller = staff(access);
        assert!(caller.may_give(false, &["people.read".into()], Some(&[])).is_err());
        // Someone who runs every club holds it wherever it is asked for.
        let mut access = Access::default();
        access.role(true, &[], None);
        assert!(staff(access).may_give(false, &["people.read".into()], Some(&[])).is_ok());
    }

    #[test]
    fn everything_means_what_is_added_later_too() {
        let mut access = Access::default();
        access.role(true, &[], None);
        let caller = staff(access);
        assert!(PERMISSIONS.iter().all(|p| caller.need(p).is_ok()));
        assert!(caller.may_give(true, &[], None).is_ok());
        // Everything at one club is not everything.
        let mut access = Access::default();
        access.role(true, &[], Some(&[Uuid::from_u128(1)]));
        assert!(staff(access).may_give(true, &[], None).is_err());
    }
}
