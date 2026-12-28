//! Passkeys, checked by webauthn-rs. They are made for one address, so a false page can do nothing with them, and each
//! use needs the finger, the face or the PIN. Whose they are and where they are kept is not known here.

use chrono::Utc;
use serde_json::{Value, json};
use webauthn_rs::prelude::{AuthenticationResult, Passkey, PasskeyAuthentication, PasskeyRegistration, Uuid, Webauthn, WebauthnBuilder};

use crate::error::{Error, Result};

/// What a browser sends back is never longer.
const MOST_BYTES: usize = 20_000;
/// How long a question to a browser may be answered, in seconds. Whoever takes it out empties the place it was kept in.
const OPEN: i64 = 300;

/// A question as it is kept: what it was for, and until when it may be answered.
fn question<T: serde::Serialize>(what: &str, state: &T) -> Result<Value> {
    Ok(json!({ "for": what, "state": serde_json::to_value(state)?, "until": Utc::now().timestamp() + OPEN }))
}

fn asked<T: serde::de::DeserializeOwned>(what: &str, mut question: Value) -> Option<T> {
    let open = question["for"] == what && question["until"].as_i64().is_some_and(|until| Utc::now().timestamp() <= until);
    open.then(|| serde_json::from_value(question["state"].take()).ok()).flatten()
}

fn sent<T: serde::de::DeserializeOwned>(answer: &str) -> Option<T> {
    (answer.len() <= MOST_BYTES).then(|| serde_json::from_str(answer).ok()).flatten()
}

fn at(address: &str) -> Result<Webauthn> {
    let url = url::Url::parse(address).map_err(|e| Error::Broken(e.into()))?;
    // A browser takes none for an address that is only numbers.
    let host = url.domain().ok_or_else(|| Error::because(404, "way_off", "Passkeys need an address with a name, and not one of only numbers."))?;
    WebauthnBuilder::new(host, &url).and_then(|b| b.rp_name("Harbor").build()).map_err(|e| Error::Broken(e.into()))
}

/// What to ask a browser for so that somebody gets a new passkey, and what to keep until it answers.
pub fn ask_for_new(address: &str, whose: Uuid, email: &str, name: &str, have: &[Passkey]) -> Result<(Value, Value)> {
    let have = have.iter().map(|k| k.cred_id().clone()).collect();
    let (ask, state) = at(address)?.start_passkey_registration(whose, email, name, Some(have)).map_err(|e| Error::Broken(e.into()))?;
    Ok((serde_json::to_value(ask)?["publicKey"].take(), question("new", &state)?))
}

/// The new passkey. None when the answer is wrong or late.
pub fn read_new(address: &str, kept: Value, answer: &str) -> Result<Option<Passkey>> {
    let (Some(state), Some(answer)) = (asked::<PasskeyRegistration>("new", kept), sent(answer)) else { return Ok(None) };
    Ok(at(address)?.finish_passkey_registration(&answer, &state).inspect_err(|e| tracing::warn!(error = %e, "a new passkey was refused")).ok())
}

/// What to ask a browser for so that it uses one of these, and what to keep until it answers.
pub fn ask_for_one_of(address: &str, these: &[Passkey]) -> Result<(Value, Value)> {
    let (ask, state) = at(address)?.start_passkey_authentication(these).map_err(|e| Error::Broken(e.into()))?;
    Ok((serde_json::to_value(ask)?["publicKey"].take(), question("use", &state)?))
}

/// Which one was used. None when the answer is wrong or late, or nobody showed the device who they are.
pub fn read_use(address: &str, kept: Value, answer: &str) -> Result<Option<AuthenticationResult>> {
    let (Some(state), Some(answer)) = (asked::<PasskeyAuthentication>("use", kept), sent(answer)) else { return Ok(None) };
    let done = at(address)?.finish_passkey_authentication(&answer, &state).inspect_err(|e| tracing::warn!(error = %e, "a passkey was refused")).ok();
    Ok(done.filter(AuthenticationResult::user_verified))
}
