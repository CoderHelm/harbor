//! Seals a secret so that only the holder of one private key can open it, and only as what it was sealed as.
//!
//! One byte for the version, then the public half of a key made for this one secret, then the
//! secret under AES-256-GCM. X25519 and HKDF-SHA256 make the key.

use anyhow::anyhow;
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::agreement::{self, PrivateKey, UnparsedPublicKey, X25519};
use aws_lc_rs::encoding::{AsBigEndian, Curve25519SeedBin};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::hkdf::{HKDF_SHA256, Salt};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;

const VERSION: u8 = 1;
const PUBLIC: usize = 32;

pub struct Key(PrivateKey);

impl Key {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self(PrivateKey::generate(&X25519).map_err(|_| anyhow!("could not make a sealing key"))?))
    }

    /// The key as it is kept.
    pub fn text(&self) -> anyhow::Result<String> {
        let seed: Curve25519SeedBin = self.0.as_be_bytes().map_err(|_| anyhow!("could not read the sealing key"))?;
        Ok(BASE64_STANDARD.encode(seed.as_ref()))
    }

    pub fn from_text(text: &str) -> anyhow::Result<Self> {
        let bytes = BASE64_STANDARD.decode(text.trim())?;
        Ok(Self(PrivateKey::from_private_key(&X25519, &bytes).map_err(|_| anyhow!("the sealing key is damaged"))?))
    }

    /// The half anyone may have. It only seals.
    pub fn public(&self) -> anyhow::Result<String> {
        Ok(BASE64_STANDARD.encode(public_of(&self.0).map_err(|_| anyhow!("could not read the sealing key"))?))
    }

    /// Nothing when it was sealed for another key or as something else, or was changed.
    pub fn open(&self, what: &str, sealed: &str) -> Option<Vec<u8>> {
        let bytes = BASE64_STANDARD.decode(sealed).ok()?;
        let (&version, rest) = bytes.split_first()?;
        if version != VERSION || rest.len() < PUBLIC {
            return None;
        }
        let (once, secret) = rest.split_at(PUBLIC);
        let key = agree(&self.0, once, once, &public_of(&self.0).ok()?).ok()?;
        let mut secret = secret.to_vec();
        let length = key.open_in_place(nonce(), about(what), &mut secret).ok()?.len();
        secret.truncate(length);
        Some(secret)
    }
}

/// `what` says what the secret is and whose. Opening it takes the same words.
pub fn seal(public: &str, what: &str, secret: &[u8]) -> anyhow::Result<String> {
    let public = BASE64_STANDARD.decode(public)?;
    let sealed = || -> Result<Vec<u8>, Unspecified> {
        let mine = PrivateKey::generate(&X25519)?;
        let once = public_of(&mine)?;
        let mut secret = secret.to_vec();
        agree(&mine, &public, &once, &public)?.seal_in_place_append_tag(nonce(), about(what), &mut secret)?;
        Ok([&[VERSION][..], once.as_slice(), &secret].concat())
    };
    Ok(BASE64_STANDARD.encode(sealed().map_err(|_| anyhow!("could not seal a secret"))?))
}

fn public_of(key: &PrivateKey) -> Result<Vec<u8>, Unspecified> {
    Ok(key.compute_public_key()?.as_ref().to_vec())
}

fn agree(mine: &PrivateKey, theirs: &[u8], once: &[u8], home: &[u8]) -> Result<LessSafeKey, Unspecified> {
    agreement::agree(mine, UnparsedPublicKey::new(&X25519, theirs), Unspecified, |shared| {
        let info: [&[u8]; 3] = [b"harbor sealed", once, home];
        let key = Salt::new(HKDF_SHA256, &[]).extract(shared);
        Ok(LessSafeKey::new(UnboundKey::from(key.expand(&info, &AES_256_GCM)?)))
    })
}

/// Always the same, which is safe because every key seals one secret and is then gone.
fn nonce() -> Nonce {
    Nonce::assume_unique_for_key([0; NONCE_LEN])
}

fn about(what: &str) -> Aad<Vec<u8>> {
    Aad::from([&[VERSION][..], what.as_bytes()].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHAT: &str = "provider/7/client_secret";

    #[test]
    fn opens_with_its_key_and_for_what_it_was_sealed_as() {
        let key = Key::new().unwrap();
        let sealed = seal(&key.public().unwrap(), WHAT, b"a kept secret").unwrap();
        assert_eq!(key.open(WHAT, &sealed).unwrap(), b"a kept secret");
        let again = Key::from_text(&key.text().unwrap()).unwrap();
        assert_eq!(again.open(WHAT, &sealed).unwrap(), b"a kept secret");
        assert_ne!(seal(&key.public().unwrap(), WHAT, b"a kept secret").unwrap(), sealed);

        assert!(Key::new().unwrap().open(WHAT, &sealed).is_none(), "another key");
        for what in ["provider/8/client_secret", "provider/7/pass", ""] {
            assert!(key.open(what, &sealed).is_none(), "{what}");
        }
    }

    #[test]
    fn any_changed_or_missing_byte_is_noticed() {
        let key = Key::new().unwrap();
        let sealed = BASE64_STANDARD.decode(seal(&key.public().unwrap(), WHAT, b"a kept secret").unwrap()).unwrap();
        for n in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[n] ^= 1;
            assert!(key.open(WHAT, &BASE64_STANDARD.encode(changed)).is_none(), "byte {n} changed");
            assert!(key.open(WHAT, &BASE64_STANDARD.encode(&sealed[..n])).is_none(), "cut at {n}");
        }
        assert!(key.open(WHAT, "not base64!").is_none());
    }

    /// Made by another program from the description at the top, so the format cannot drift unseen.
    #[test]
    fn a_value_sealed_elsewhere_opens() {
        let key = Key::from_text(&BASE64_STANDARD.encode([7; 32])).unwrap();
        let sealed = "AVfbSzWfI65eFG5OJRIFZwRyJQY0jBUMFHU9DJM9BNQhkTqYT/L04DqAbzcsRqF+YCEH6A0IBo0iNnoMaqg=";
        assert_eq!(key.open(WHAT, sealed).unwrap(), b"a kept secret");
    }
}
