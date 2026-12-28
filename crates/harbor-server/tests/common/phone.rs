//! What a phone does with passkeys, and what a bad one could do.

use std::sync::atomic::{AtomicU32, Ordering};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as B64;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Somebody was there, and showed the phone who they are.
pub const SEEN: u8 = 0x05;
/// Somebody was there. Nobody knows who.
pub const TOUCHED: u8 = 0x01;

pub struct Phone {
    pair: EcdsaKeyPair,
    pub id: [u8; 32],
    pub count: AtomicU32,
}

impl Phone {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new()).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
        Phone { pair, id: rand::random(), count: AtomicU32::new(1) }
    }

    fn client(kind: &str, ask: &Value, origin: &str) -> String {
        json!({ "type": kind, "challenge": ask["challenge"], "origin": origin, "crossOrigin": false }).to_string()
    }

    fn head(&self, host: &str, flags: u8) -> Vec<u8> {
        [&Sha256::digest(host)[..], &[flags], &self.count.fetch_add(1, Ordering::SeqCst).to_be_bytes()].concat()
    }

    fn sent(&self, response: Value) -> String {
        json!({ "id": B64.encode(self.id), "rawId": B64.encode(self.id), "type": "public-key", "extensions": {}, "response": response }).to_string()
    }

    /// A new passkey, on a page at this origin and for this host.
    pub fn create(&self, ask: &Value, origin: &str, host: &str, flags: u8) -> String {
        let point = self.pair.public_key().as_ref();
        let key = [&[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32][..], &point[1..33], &[0x22, 0x58, 32], &point[33..65]].concat();
        let data = [&self.head(host, flags | 0x40)[..], &[0; 16], &[0, 32], &self.id, &key].concat();
        let made = [&b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58"[..], &[data.len() as u8], &data].concat();
        let client = Self::client("webauthn.create", ask, origin);
        self.sent(json!({ "clientDataJSON": B64.encode(client), "attestationObject": B64.encode(made), "transports": ["internal"] }))
    }

    /// Uses it.
    pub fn get(&self, ask: &Value, origin: &str, host: &str, flags: u8) -> String {
        let (client, data) = (Self::client("webauthn.get", ask, origin), self.head(host, flags));
        let mark = self.pair.sign(&SystemRandom::new(), &[&data[..], &Sha256::digest(&client)].concat()).unwrap();
        self.sent(json!({ "clientDataJSON": B64.encode(client), "authenticatorData": B64.encode(data), "signature": B64.encode(mark), "userHandle": null }))
    }
}
