//! Tokens tied to a key: DPoP, RFC 9449. A token that was copied is of no use without the key, which
//! a browser or a phone does not hand out.

use aws_lc_rs::hmac;
use axum::http::HeaderMap;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::Utc;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use url::Url;

use super::door::refuse;
use crate::auth::hash;
use crate::error::{Error, Result};

/// The only way of signing that is taken. Every browser and phone can do it.
pub const ALGORITHM: &str = "ES256";
/// How far a clock may be off. A phone that is further off uses a value of ours instead.
const CLOCK: i64 = 60;
/// How long a value we gave out can be used in proofs.
const NONCE_LASTS: i64 = 300;

/// A proof that is good for this one request.
pub struct Proof {
    /// The RFC 7638 thumbprint of the key that made it.
    pub print: String,
    /// The key as the 65 bytes of its point.
    pub point: Vec<u8>,
    /// Whether it carries a value we gave out, so that it cannot have been made long ago.
    pub fresh: bool,
}

/// What Harbor knows about itself, for checking what a proof was made for.
#[derive(Clone)]
pub struct Own {
    pub address: Option<String>,
    proof_key: String,
}

impl Own {
    pub async fn read(pool: &PgPool) -> Result<Own> {
        Self::read_with(&mut *pool.acquire().await?).await
    }

    pub async fn read_with(db: &mut PgConnection) -> Result<Own> {
        let (address, proof_key) = sqlx::query_as("SELECT address, proof_key FROM members.setting").fetch_one(db).await?;
        Ok(Own { address, proof_key })
    }

    fn sealing(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, self.proof_key.as_bytes())
    }

    /// A value for the next proofs. It is only a time and our mark on it, so nothing has to be stored.
    pub fn nonce(&self) -> String {
        let at = Utc::now().timestamp().to_be_bytes();
        BASE64_URL_SAFE_NO_PAD.encode([&at[..], hmac::sign(&self.sealing(), &at).as_ref()].concat())
    }

    fn gave(&self, nonce: &str) -> bool {
        let Ok(bytes) = BASE64_URL_SAFE_NO_PAD.decode(nonce) else { return false };
        let Some((at, mark)) = bytes.split_first_chunk::<8>() else { return false };
        let age = Utc::now().timestamp().saturating_sub(i64::from_be_bytes(*at));
        hmac::verify(&self.sealing(), at, mark).is_ok() && (0..=NONCE_LASTS).contains(&age)
    }
}

#[derive(Deserialize)]
struct Claims {
    jti: String,
    htm: String,
    htu: String,
    iat: i64,
    ath: Option<String>,
    nonce: Option<String>,
}

pub fn bad(why: &str) -> Error {
    refuse(401, "invalid_dpop_proof", format!("The DPoP proof is not good: {why}."))
}

pub fn needs_nonce() -> Error {
    refuse(401, "use_dpop_nonce", "Make the proof again with the value in the DPoP-Nonce header.")
}

fn is_here(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Whether the proof was made for this address. On a developer's machine its names are all the same place.
fn made_for(own: &str, path: &str, htu: &str) -> bool {
    let (Ok(own), Ok(it)) = (Url::parse(own), Url::parse(htu)) else { return false };
    let port = |u: &Url| u.port_or_known_default();
    let same_place = own.origin() == it.origin() || (is_here(&own) && is_here(&it) && own.scheme() == it.scheme() && port(&own) == port(&it));
    same_place && it.path() == path && it.username().is_empty() && it.password().is_none()
}

/// The public key in the head of a proof, its thumbprint and its point. A key of another kind, or
/// one with its private half, is refused.
fn key(head: &str) -> Option<(DecodingKey, String, Vec<u8>)> {
    let head: Value = serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(head).ok()?).ok()?;
    let jwk = head.get("jwk")?;
    let text = |name: &str| jwk.get(name).and_then(Value::as_str);
    if head.get("typ")?.as_str()? != "dpop+jwt" || head.get("alg")?.as_str()? != ALGORITHM || head.get("crit").is_some() {
        return None;
    }
    if text("kty")? != "EC" || text("crv")? != "P-256" || jwk.get("d").is_some() {
        return None;
    }
    let (x, y) = (text("x")?, text("y")?);
    // One key has one way to be written, or it would have several thumbprints.
    let half = |c: &str| BASE64_URL_SAFE_NO_PAD.decode(c).ok().filter(|b| b.len() == 32);
    let point = [vec![4], half(x)?, half(y)?].concat();
    let print = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#)));
    Some((DecodingKey::from_ec_components(x, y).ok()?, print, point))
}

/// Checks the proof of a request and uses it up. None when it carries none. `token` is the access token it came with.
pub async fn check(pool: &PgPool, own: &Own, headers: &HeaderMap, method: &str, path: &str, token: Option<&str>) -> Result<Option<Proof>> {
    let mut all = headers.get_all("dpop").iter();
    let Some(sent) = all.next() else { return Ok(None) };
    if all.next().is_some() {
        return Err(bad("send one, not several"));
    }
    let sent = sent.to_str().ok().filter(|s| s.len() < 4000).ok_or_else(|| bad("it cannot be read"))?;
    let (key, print, point) = sent.split('.').next().and_then(key).ok_or_else(|| bad("it needs typ dpop+jwt, alg ES256 and a public P-256 key"))?;
    let mut rules = Validation::new(Algorithm::ES256);
    rules.required_spec_claims.clear();
    rules.validate_exp = false;
    rules.validate_aud = false;
    let claims = jsonwebtoken::decode::<Claims>(sent, &key, &rules).map_err(|_| bad("its signature or its claims are wrong"))?.claims;
    if claims.htm != method {
        return Err(bad("it was made for another method"));
    }
    let Some(address) = &own.address else {
        return Err(refuse(400, "address_needed", "Harbor does not know its own address yet. Somebody who looks after its settings has to save it."));
    };
    if !made_for(address, path, &claims.htu) {
        return Err(bad("it was made for another address"));
    }
    if claims.ath != token.map(|t| BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(t.as_bytes()))) {
        return Err(bad("it was made for another token"));
    }
    if !(8..=200).contains(&claims.jti.len()) {
        return Err(bad("jti has to be 8 to 200 characters"));
    }
    let fresh = match &claims.nonce {
        Some(nonce) if own.gave(nonce) => true,
        None if claims.iat.abs_diff(Utc::now().timestamp()) <= CLOCK as u64 => false,
        _ => return Err(needs_nonce()),
    };
    let first = sqlx::query("INSERT INTO members.proof_used (hash, expires_at) VALUES ($1, now() + make_interval(secs => $2)) ON CONFLICT DO NOTHING")
        .bind(hash(&format!("{print} {}", claims.jti)))
        .bind((NONCE_LASTS + 2 * CLOCK) as f64)
        .execute(pool)
        .await?;
    if first.rows_affected() == 0 {
        return Err(bad("it was used before"));
    }
    Ok(Some(Proof { print, point, fresh }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_is_for_one_address() {
        let own = "https://harbor.example.com";
        assert!(made_for(own, "/v1/me", "https://harbor.example.com/v1/me"));
        assert!(made_for(own, "/v1/me", "https://HARBOR.example.com:443/v1/me?x=1#y"));
        for other in [
            "https://evil.example.com/v1/me",
            "http://harbor.example.com/v1/me",
            "https://harbor.example.com/v1/me/",
            "https://a@harbor.example.com/v1/me",
            "/v1/me",
            "",
        ] {
            assert!(!made_for(own, "/v1/me", other), "{other}");
        }
        assert!(made_for("http://localhost:4600", "/v1/me", "http://127.0.0.1:4600/v1/me"));
        assert!(!made_for("http://localhost:4600", "/v1/me", "http://127.0.0.1:4601/v1/me"));
    }

    #[test]
    fn only_a_value_we_gave_out_lately_counts() {
        let own = Own { address: None, proof_key: crate::auth::secret() };
        let nonce = own.nonce();
        assert!(own.gave(&nonce));
        assert!(!Own { address: None, proof_key: crate::auth::secret() }.gave(&nonce));
        assert!(!own.gave(&nonce[..0]) && !own.gave(&nonce[..4]) && !own.gave(&nonce[..nonce.len() - 2]));
        for off in [-NONCE_LASTS - 1, 60] {
            let at = (Utc::now().timestamp() + off).to_be_bytes();
            let made = [&at[..], hmac::sign(&own.sealing(), &at).as_ref()].concat();
            assert!(!own.gave(&BASE64_URL_SAFE_NO_PAD.encode(made)), "{off}");
        }
    }
}
