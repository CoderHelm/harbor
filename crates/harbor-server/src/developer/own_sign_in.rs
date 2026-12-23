//! A club that has a sign-in for its members already: its server hands over a token it signed, and gets a
//! sign-in here for it (token exchange, RFC 8693). The token is good for minutes, for one app and once.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::door::{Member, Site, refuse};
use super::me::begun;
use super::oauth;
use super::proof::Own;
use crate::app::App;
use crate::auth::{Caller, hash};
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result};

pub const EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
pub const JWT: &str = "urn:ietf:params:oauth:token-type:jwt";
/// How long such a token may be good for.
const LONGEST: i64 = 600;
const CLOCK: i64 = 60;

/// A club's own sign-in, for one of its apps.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct OwnSignIn {
    /// What stands in `iss` of the tokens it signs.
    #[schema(example = "https://login.example.com")]
    pub issuer: String,
    /// What has to stand in `aud`: Harbor's own address, unless you choose another.
    #[schema(example = "https://harbor.example.com")]
    pub audience: String,
    /// The public keys it signs with, as a JSON Web Key Set. Up to five, so that they can be changed without a gap.
    #[schema(value_type = Object)]
    pub keys: Value,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct OwnSignInFields {
    pub issuer: String,
    /// Leave out for Harbor's own address.
    pub audience: Option<String>,
    #[schema(value_type = Object)]
    pub keys: Value,
}

/// The ways of signing that a key of this kind is good for. Never one with a shared secret, and never `none`.
fn algorithms(key: &Value) -> &'static [Algorithm] {
    match (key["kty"].as_str(), key["crv"].as_str()) {
        (Some("RSA"), _) => &[Algorithm::RS256, Algorithm::PS256],
        (Some("EC"), Some("P-256")) => &[Algorithm::ES256],
        (Some("OKP"), Some("Ed25519")) => &[Algorithm::EdDSA],
        _ => &[],
    }
}

fn check_keys(keys: &Value) -> Result<()> {
    let bad = |why: &str| Err(Error::invalid("keys", why));
    let Some(all) = keys["keys"].as_array().filter(|k| (1..=5).contains(&k.len())) else {
        return bad("Paste a JSON Web Key Set with one to five keys.");
    };
    let mut names: Vec<&str> = Vec::new();
    for key in all {
        if ["d", "p", "q", "dp", "dq", "qi", "k", "oth"].iter().any(|private| key.get(private).is_some()) {
            return bad("That holds a private key. Make a new one, since this one has been seen, and paste only its public half.");
        }
        if algorithms(key).is_empty() {
            return bad("Use RSA, P-256 or Ed25519 keys.");
        }
        let half = |name: &str| key[name].as_str().is_none_or(|v| BASE64_URL_SAFE_NO_PAD.decode(v).is_ok_and(|v| v.len() == 32));
        if !half("x") || !half("y") {
            return bad("One of the keys cannot be read.");
        }
        let short = key["n"].as_str().is_some_and(|n| BASE64_URL_SAFE_NO_PAD.decode(n).map_or(0, |n| n.len()) < 256);
        if short {
            return bad("Use an RSA key of at least 2048 bits.");
        }
        match key["kid"].as_str() {
            Some(kid) if !kid.is_empty() && !names.contains(&kid) => names.push(kid),
            _ => return bad("Give every key its own kid."),
        }
    }
    let known = serde_json::from_value::<JwkSet>(keys.clone()).ok();
    if !known.is_some_and(|k| k.keys.iter().all(|k| DecodingKey::from_jwk(k).is_ok())) {
        return bad("One of the keys cannot be read.");
    }
    Ok(())
}

async fn open(db: &mut PgConnection, id: Uuid) -> Result<bool> {
    let row: Option<bool> =
        sqlx::query_scalar("SELECT secret_hash IS NOT NULL FROM members.app WHERE id = $1 AND ended_at IS NULL FOR UPDATE").bind(id).fetch_optional(db).await?;
    row.ok_or_else(|| Error::not_found("app"))
}

async fn saved(db: &mut PgConnection, id: Uuid) -> Result<Option<OwnSignIn>> {
    Ok(sqlx::query_as("SELECT issuer, audience, keys FROM members.own_sign_in WHERE app_id = $1").bind(id).fetch_optional(db).await?)
}

/// The club's own sign-in that this app may hand over tokens of.
#[utoipa::path(get, path = "/v1/apps/{id}/own-sign-in", operation_id = "readOwnSignIn", tag = "Developers", params(("id" = Uuid, Path)),
    responses((status = 200, body = OwnSignIn), (status = 404, body = Problem)))]
pub async fn show(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<OwnSignIn>> {
    caller.need("settings.manage")?;
    let mut db = app.pool.acquire().await?;
    open(&mut db, id).await?;
    saved(&mut db, id).await?.map(Json).ok_or_else(|| Error::not_found("own sign-in"))
}

/// Let an app hand over tokens that your own sign-in signed. The app needs a secret. Whoever can sign with these keys can be any member that is linked, so guard them well.
#[utoipa::path(put, path = "/v1/apps/{id}/own-sign-in", operation_id = "saveOwnSignIn", tag = "Developers", params(("id" = Uuid, Path)), request_body = OwnSignInFields,
    responses((status = 200, body = OwnSignIn), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<OwnSignInFields>) -> Result<Answer> {
    admin(&caller)?;
    check_keys(&body.keys)?;
    let issuer = body.issuer.trim();
    if issuer.is_empty() || issuer.len() > 500 {
        return Err(Error::invalid("issuer", "Write what your sign-in puts in iss."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/apps/{id}/own-sign-in")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    if !open(tx, id).await? {
        return Err(Error::conflict("Make a secret for this app first. Only a server may hand over tokens."));
    }
    let audience = body.audience.as_deref().map(str::trim).filter(|a| !a.is_empty()).map(String::from);
    let audience = match audience {
        Some(audience) => audience,
        None => Own::read_with(tx).await?.address.ok_or_else(|| Error::invalid("audience", "Save Harbor's own address first, or write an audience."))?,
    };
    let before = saved(tx, id).await?;
    let other_issuer = before.as_ref().is_some_and(|b| b.issuer != issuer);
    if other_issuer {
        // The same id from another issuer may be somebody else.
        sqlx::query("DELETE FROM members.identity WHERE app_id = $1").bind(id).execute(&mut **tx).await?;
    }
    if other_issuer || before.as_ref().is_some_and(|b| key_gone(&b.keys, &body.keys)) {
        // A key is taken out because it is old or because somebody else has it, and nobody can tell which sign-ins were theirs.
        signed_out(tx, id).await?;
    }
    sqlx::query(
        "INSERT INTO members.own_sign_in (app_id, issuer, audience, keys) VALUES ($1, $2, $3, $4)
         ON CONFLICT (app_id) DO UPDATE SET issuer = excluded.issuer, audience = excluded.audience, keys = excluded.keys",
    )
    .bind(id)
    .bind(issuer)
    .bind(&audience)
    .bind(&body.keys)
    .execute(&mut **tx)
    .await?;
    let after = OwnSignIn { issuer: issuer.into(), audience, keys: body.keys };
    let before = before.map(serde_json::to_value).transpose()?;
    audit(tx, &caller.actor(), "app.own_sign_in_saved", ("app", id), None, before, Some(serde_json::to_value(&after)?)).await?;
    touched(tx, &caller, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &after)?).await
}

/// Stop taking tokens of the club's own sign-in, and sign out everybody who came in with one.
#[utoipa::path(delete, path = "/v1/apps/{id}/own-sign-in", operation_id = "removeOwnSignIn", tag = "Developers", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    admin(&caller)?;
    let mut change = match change::begin(&app, &caller, &headers, &id, "DELETE /v1/apps/own-sign-in").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    open(tx, id).await?;
    let gone = sqlx::query("DELETE FROM members.own_sign_in WHERE app_id = $1").bind(id).execute(&mut **tx).await?;
    if gone.rows_affected() == 0 {
        return Err(Error::not_found("own sign-in"));
    }
    sqlx::query("DELETE FROM members.identity WHERE app_id = $1").bind(id).execute(&mut **tx).await?;
    signed_out(tx, id).await?;
    audit(tx, &caller.actor(), "app.own_sign_in_removed", ("app", id), None, None, None).await?;
    touched(tx, &caller, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &())?).await
}

/// Ends the sign-ins that came from the club's own.
async fn signed_out(tx: &mut PgConnection, id: Uuid) -> Result<()> {
    sqlx::query("UPDATE members.session SET ended_at = now(), ended_why = 'by_staff' WHERE app_id = $1 AND 'own' = ANY(ways) AND ended_at IS NULL")
        .bind(id)
        .execute(tx)
        .await?;
    Ok(())
}

/// Whether one of these keys is not there any more. The name of a key says nothing: another one can get it.
fn key_gone(before: &Value, now: &Value) -> bool {
    let all = |set: &Value| -> Vec<Vec<Value>> {
        let itself = |key: &Value| ["kty", "crv", "x", "y", "n", "e"].iter().map(|part| key[part].clone()).collect();
        set["keys"].as_array().into_iter().flatten().map(itself).collect()
    };
    let now = all(now);
    all(before).iter().any(|key| !now.contains(key))
}

/// Whose account this is, and the email the link stands on. Everything it stands on stays until this transaction is over.
pub async fn linked(tx: &mut PgConnection, app: Uuid, who: &Said) -> Result<Option<(Uuid, String)>> {
    const LINK: &str = "SELECT person_id, email FROM members.identity WHERE app_id = $1 AND issuer = $2 AND subject = $3";
    let found: Option<(Uuid, String)> = sqlx::query_as(LINK).bind(app).bind(&who.issuer).bind(&who.subject).fetch_optional(&mut *tx).await?;
    let Some((person, email)) = found else { return Ok(None) };
    hold(tx, person, &email).await?;
    // Read again after the lock, which may have waited for whoever ended it.
    let now: Option<(Uuid, String)> = sqlx::query_as(LINK).bind(app).bind(&who.issuer).bind(&who.subject).fetch_optional(&mut *tx).await?;
    Ok(now.filter(|n| *n == (person, email)))
}

/// Locks somebody and their email, so that whatever ends either comes before this or after it.
async fn hold(tx: &mut PgConnection, person: Uuid, email: &str) -> Result<()> {
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR SHARE").bind(person).execute(&mut *tx).await?;
    sqlx::query("SELECT 1 FROM people.person_contact WHERE person_id = $1 AND kind = 'email' AND ended_at IS NULL AND lower(value) = $2 FOR SHARE")
        .bind(person)
        .bind(email)
        .execute(tx)
        .await?;
    Ok(())
}

async fn touched(tx: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<()> {
    let version: i32 = sqlx::query_scalar("UPDATE members.app SET version = version + 1, updated_at = now() WHERE id = $1 RETURNING version")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    event(tx, &caller.actor(), "app.changed", ("app", id), version, json!({})).await
}

fn admin(caller: &Caller) -> Result<()> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()
}

/// Who a token says it is.
pub struct Said {
    pub issuer: String,
    pub subject: String,
    /// When they typed a password or used a key there. Long ago when the token does not say.
    pub proved_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Value,
    exp: i64,
    iat: i64,
    jti: String,
    auth_time: Option<i64>,
}

/// Checks a token of the club's own sign-in and uses it up.
pub async fn read(tx: &mut PgConnection, site: &Site, token: &str) -> Result<Said> {
    let bad = |why: &str| refuse(400, "invalid_grant", format!("The token of your own sign-in is not good: {why}."));
    let Some(own) = saved(tx, site.id).await? else {
        return Err(refuse(400, "unauthorized_client", "Nobody has set up your own sign-in for this app yet."));
    };
    if token.len() > 8000 {
        return Err(bad("it is too long"));
    }
    let head = jsonwebtoken::decode_header(token).map_err(|_| bad("it cannot be read"))?;
    // A proof or an access token that somebody signed with the same key is not a sign-in.
    if head.typ.as_deref().is_some_and(|t| !t.eq_ignore_ascii_case("jwt")) {
        return Err(bad("typ has to be JWT"));
    }
    let key = own.keys["keys"].as_array().into_iter().flatten().find(|k| k["kid"].as_str() == head.kid.as_deref() && head.kid.is_some());
    let key = key.ok_or_else(|| bad("its kid is not one of the keys you saved"))?;
    // What the key is for decides, and not what the token says about itself.
    if !algorithms(key).contains(&head.alg) {
        return Err(bad("it is signed in a way this key is not for"));
    }
    let key = serde_json::from_value(key.clone()).ok().and_then(|k| DecodingKey::from_jwk(&k).ok()).ok_or_else(|| bad("its key cannot be read"))?;
    let mut rules = Validation::new(head.alg);
    rules.set_issuer(&[&own.issuer]);
    rules.set_audience(&[&own.audience]);
    rules.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    rules.validate_nbf = true;
    rules.leeway = CLOCK as u64;
    let said =
        jsonwebtoken::decode::<Claims>(token, &key, &rules).map_err(|_| bad("its signature, iss, aud or exp is wrong, or iat or jti is missing"))?.claims;
    if said.aud.as_array().is_some_and(|a| a.len() != 1) {
        return Err(bad("it is made for several places"));
    }
    let now = Utc::now().timestamp();
    if said.iat > now + CLOCK || said.iat < now - LONGEST || said.exp - said.iat > LONGEST {
        return Err(bad("it may be good for ten minutes at most"));
    }
    if said.sub.is_empty() || said.sub.len() > 500 || !(8..=200).contains(&said.jti.len()) {
        return Err(bad("sub is empty, or jti is not 8 to 200 characters"));
    }
    let first = sqlx::query("INSERT INTO members.proof_used (hash, expires_at) VALUES ($1, now() + make_interval(secs => $2)) ON CONFLICT DO NOTHING")
        .bind(hash(&format!("own {} {}", site.id, said.jti)))
        .bind((LONGEST + 2 * CLOCK) as f64)
        .execute(tx)
        .await?;
    if first.rows_affected() == 0 {
        return Err(bad("it was used before"));
    }
    let long_ago = Utc::now() - Duration::days(1);
    let proved_at = said.auth_time.and_then(|t| DateTime::from_timestamp(t.min(now), 0)).unwrap_or(long_ago);
    Ok(Said { issuer: said.iss, subject: said.sub, proved_at })
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewIdentity {
    /// A token your own sign-in signed for this member.
    #[serde(skip_serializing)]
    pub token: String,
}

/// Link the member who is signed in to their account in the club's own sign-in, so that its tokens sign them in from now on. Needs a sign-in from the last ten minutes.
#[utoipa::path(post, path = "/v1/me/identity", operation_id = "linkMyAccount", tag = "Me", request_body = NewIdentity, params(("Idempotency-Key" = String, Header)),
    responses((status = 204), (status = 400, body = Problem), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn link(State(app): State<App>, me: Member, headers: HeaderMap, Json(body): Json<NewIdentity>) -> Result<Answer> {
    me.sure(&app).await?;
    // What is compared for a repeat is a fingerprint, so the token is not kept.
    let mut change = begun!(app, me, headers, &hash(&body.token), "POST /v1/me/identity");
    let tx = &mut change.tx;
    let site = Site::held(tx, me.site.id).await?.ok_or_else(Error::signed_out)?;
    let email: String = sqlx::query_scalar("SELECT email FROM members.session WHERE id = $1").bind(me.session).fetch_one(&mut **tx).await?;
    hold(tx, me.id, &email).await?;
    // Asked again after the locks: the app or the member may have ended this sign-in since it was looked at.
    let stands: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.live_sign_in WHERE session_id = $1)").bind(me.session).fetch_one(&mut **tx).await?;
    if !stands {
        return Err(Error::signed_out());
    }
    let said = read(tx, &site, &body.token).await?;
    let linked = sqlx::query(
        "INSERT INTO members.identity (id, person_id, email, app_id, issuer, subject) SELECT $1, person_id, email, app_id, $3, $4 FROM members.session WHERE id = $2 ON CONFLICT DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(me.session)
    .bind(&said.issuer)
    .bind(&said.subject)
    .execute(&mut **tx)
    .await?;
    if linked.rows_affected() == 0 {
        let mine: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.identity WHERE app_id = $1 AND issuer = $2 AND subject = $3 AND person_id = $4)")
                .bind(me.site.id)
                .bind(&said.issuer)
                .bind(&said.subject)
                .bind(me.id)
                .fetch_one(&mut **tx)
                .await?;
        if !mine {
            return Err(Error::conflict("That account is linked to another member."));
        }
    } else {
        oauth::note_way(tx, Some(me.site.id), me.id, "member.account_linked", Some(json!({ "account": me.site.name, "with_id": me.site.id }))).await?;
    }
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &())?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_keys_of_a_good_kind_are_saved() {
        let good = json!({ "kty": "OKP", "crv": "Ed25519", "kid": "a", "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo" });
        assert!(check_keys(&json!({ "keys": [good] })).is_ok());
        let with = |name: &str, value: Value| {
            let mut key = good.clone();
            key[name] = value;
            json!({ "keys": [key] })
        };
        for bad in [
            json!({}),
            json!({ "keys": [] }),
            json!({ "keys": [good, good] }),
            json!({ "keys": [{ "kty": "oct", "kid": "a", "k": "c2VjcmV0" }] }),
            json!({ "keys": [{ "kty": "RSA", "kid": "a", "e": "AQAB", "n": "AAAA" }] }),
            with("d", json!("AAAA")),
            with("kid", Value::Null),
            with("x", json!("AAAA")),
        ] {
            assert!(check_keys(&bad).is_err(), "{bad}");
        }
    }
}
