//! Passkeys, checked by webauthn-rs. They are made for Harbor's own address, so a false page can do nothing with them.

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::Utc;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential, Webauthn, WebauthnBuilder,
};

use super::door::refuse;
use super::proof::Own;
use crate::error::{Error, Result};

/// More than anybody has devices.
const MOST: i64 = 20;
/// What a browser sends back is never longer.
const MOST_BYTES: usize = 20_000;
/// How long a question to a browser may be answered, in seconds. It is kept with the browser's own attempt or
/// visit, and whoever takes it out empties the place.
const OPEN: i64 = 300;

/// What a browser sent back, read together with the form it came in. Its length is looked at before anything reads it.
#[derive(Default)]
pub enum Answered {
    /// Nothing, or nothing a browser would send.
    #[default]
    No,
    New(Box<RegisterPublicKeyCredential>),
    Use(Box<PublicKeyCredential>),
}

impl<'de> Deserialize<'de> for Answered {
    fn deserialize<D: Deserializer<'de>>(from: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        if text.len() > MOST_BYTES {
            return Ok(Self::No);
        }
        let made = serde_json::from_str(&text).ok().map(Self::New);
        Ok(made.or_else(|| serde_json::from_str(&text).ok().map(Self::Use)).unwrap_or_default())
    }
}

fn question<T: serde::Serialize>(state: &T, person: Option<Uuid>) -> Result<Value> {
    Ok(json!({ "state": serde_json::to_value(state)?, "person": person, "until": Utc::now().timestamp() + OPEN }))
}

fn asked<T: serde::de::DeserializeOwned>(mut question: Value, person: Option<Uuid>) -> Option<T> {
    let open = question["until"].as_i64().is_some_and(|until| Utc::now().timestamp() <= until) && question["person"] == json!(person);
    open.then(|| serde_json::from_value(question["state"].take()).ok()).flatten()
}

fn here(own: &Own) -> Result<Webauthn> {
    let address = own.address.as_deref().ok_or_else(off)?;
    let url = url::Url::parse(address).map_err(|e| Error::Broken(e.into()))?;
    let host = url.host_str().ok_or_else(off)?;
    WebauthnBuilder::new(host, &url).and_then(|b| b.rp_name("Harbor").build()).map_err(|e| Error::Broken(e.into()))
}

pub fn off() -> Error {
    refuse(404, "way_off", "Passkeys are not used here.")
}

/// Whether passkeys can be used. A browser takes none for an address that is only numbers.
pub fn can(own: &Own) -> bool {
    own.address.as_deref().and_then(|a| url::Url::parse(a).ok()).is_some_and(|u| u.domain().is_some())
}

/// What to ask a browser for so that somebody can sign in, and what to keep until it answers.
pub fn ask_for_one(own: &Own) -> Result<(Value, Value)> {
    let (ask, state) = here(own)?.start_discoverable_authentication().map_err(|e| Error::Broken(e.into()))?;
    Ok((serde_json::to_value(ask)?["publicKey"].take(), question(&state, None)?))
}

/// Whose passkey answered, and the email it stands on. When the answer is wrong, whose passkey it was said to be, if
/// anybody's.
pub async fn read_one(db: &mut PgConnection, own: &Own, state: Value, answer: &Answered) -> Result<std::result::Result<(Uuid, String), Option<Uuid>>> {
    let (Some(state), Answered::Use(answer)) = (asked::<DiscoverableAuthentication>(state, None), answer) else { return Ok(Err(None)) };
    let known = here(own)?;
    let Ok((handle, credential)) = known.identify_discoverable_authentication(answer) else { return Ok(Err(None)) };
    let row: Option<(Uuid, Uuid, String, Value)> = sqlx::query_as(
        "SELECT k.id, k.person_id, k.email, k.passkey FROM members.passkey k JOIN members.handle h ON h.person_id = k.person_id
         WHERE k.credential_id = $1 AND h.handle = $2 FOR UPDATE OF k",
    )
    .bind(BASE64_URL_SAFE_NO_PAD.encode(credential))
    .bind(handle)
    .fetch_optional(&mut *db)
    .await?;
    let Some((id, person, email, kept)) = row else { return Ok(Err(None)) };
    let mut passkey: Passkey = serde_json::from_value(kept)?;
    let done = match known.finish_discoverable_authentication_v2(answer, state, &passkey) {
        Ok(done) if done.user_verified() => done,
        Ok(_) => return Ok(Err(Some(person))),
        Err(e) => {
            tracing::warn!(error = %e, "a passkey was refused");
            return Ok(Err(Some(person)));
        }
    };
    passkey.update_credential(&done);
    sqlx::query("UPDATE members.passkey SET passkey = $2, last_used_at = now() WHERE id = $1")
        .bind(id)
        .bind(serde_json::to_value(&passkey)?)
        .execute(db)
        .await?;
    Ok(Ok((person, email)))
}

/// What to ask a browser for so that somebody gets a new passkey, and what to keep until it answers.
pub async fn ask_for_new(db: &mut PgConnection, own: &Own, person: Uuid, email: &str) -> Result<(Value, Value)> {
    let have: Vec<String> = sqlx::query_scalar("SELECT credential_id FROM members.passkey WHERE person_id = $1").bind(person).fetch_all(&mut *db).await?;
    if have.len() as i64 >= MOST {
        return Err(refuse(409, "too_many", "Remove a passkey you do not use first."));
    }
    let (handle, name): (Uuid, String) = sqlx::query_as(
        "WITH h AS (INSERT INTO members.handle (person_id) VALUES ($1) ON CONFLICT (person_id) DO UPDATE SET person_id = excluded.person_id RETURNING handle)
         SELECT h.handle, p.first_name || ' ' || p.last_name FROM h, people.person p WHERE p.id = $1",
    )
    .bind(person)
    .fetch_one(db)
    .await?;
    let have = have.iter().filter_map(|c| BASE64_URL_SAFE_NO_PAD.decode(c).ok()).collect();
    let (ask, state) = here(own)?.start_passkey_registration(handle, email, &name, Some(have)).map_err(|e| Error::Broken(e.into()))?;
    let mut ask = serde_json::to_value(ask)?["publicKey"].take();
    // The device has to keep it, since nobody types an email before using it.
    ask["authenticatorSelection"]["residentKey"] = json!("required");
    ask["authenticatorSelection"]["requireResidentKey"] = json!(true);
    Ok((ask, question(&state, Some(person))?))
}

/// Keeps a new passkey. False when the answer is wrong or late, or was asked for by somebody else.
pub async fn keep_new(db: &mut PgConnection, own: &Own, state: Value, person: Uuid, email: &str, device: &str, answer: &Answered) -> Result<bool> {
    let (Some(state), Answered::New(answer)) = (asked::<PasskeyRegistration>(state, Some(person)), answer) else { return Ok(false) };
    let made = match here(own)?.finish_passkey_registration(answer, &state) {
        Ok(made) => made,
        Err(e) => {
            tracing::warn!(error = %e, "a new passkey was refused");
            return Ok(false);
        }
    };
    let kept = sqlx::query(
        "INSERT INTO members.passkey (id, person_id, email, credential_id, passkey, device) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (credential_id) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(person)
    .bind(email)
    .bind(BASE64_URL_SAFE_NO_PAD.encode(made.cred_id()))
    .bind(serde_json::to_value(&made)?)
    .bind(device)
    .execute(db)
    .await?;
    Ok(kept.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_that_is_too_long_is_not_read() {
        let answer = |more: usize| {
            let text = json!({ "id": "AAAA", "rawId": "AAAA", "type": "public-key", "extensions": {},
                "response": { "authenticatorData": "AAAA", "clientDataJSON": "AAAA", "signature": "AAAA", "userHandle": null } });
            serde_json::from_value::<Answered>(json!(format!("{text}{}", " ".repeat(more)))).unwrap()
        };
        assert!(matches!(answer(0), Answered::Use(_)));
        assert!(matches!(answer(MOST_BYTES), Answered::No));
    }
}
