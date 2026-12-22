//! The code a member's phone shows at the door. The phone makes it by itself, also without a network, and signs it with
//! the key of its sign-in, which never leaves it. So a door can check a code with nothing but the public half, and a
//! door that is stolen can make none.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use uuid::Uuid;

use crate::access::{EntryDecision, read32, write32};

const CODE: &str = "HB2";
/// A phone shows a new one this often.
pub const NEW_EVERY: i64 = 15;
/// How long one is good. Long enough to walk up to the reader, and too short to send it to somebody.
pub const GOOD_FOR: i64 = 30;
/// A phone and a door may disagree about the time by this much.
const CLOCKS_DIFFER: i64 = 20;
/// The same reader reads the same code twice when somebody holds the phone still.
const STILL_HELD: i64 = 5;

/// What stands in a code. The pass is a random number, and only Harbor knows whose it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneCode {
    pub pass: Uuid,
    /// When it was made, in seconds.
    pub at: u32,
    signed: [u8; 64],
}

pub fn is_phone_code(text: &str) -> bool {
    text.len() > 100 && text.get(..3).is_some_and(|t| t.eq_ignore_ascii_case(CODE))
}

/// What a phone signs. The words in front keep the signature from being taken for one over anything else.
pub fn message(pass: Uuid, at: u32) -> Vec<u8> {
    [b"harbor entry code 2".as_slice(), pass.as_bytes(), &at.to_be_bytes()].concat()
}

/// Puts a code together from its signature, the two numbers of 32 bytes one after the other.
pub fn write(pass: Uuid, at: u32, signed: &[u8; 64]) -> String {
    format!("{CODE}{}", write32(&[pass.as_bytes().as_slice(), &at.to_be_bytes(), signed].concat()))
}

impl PhoneCode {
    pub fn read(text: &str) -> Option<Self> {
        let bytes = is_phone_code(text).then(|| read32(text.get(3..)?)).flatten()?;
        let (pass, rest) = bytes.split_first_chunk::<16>()?;
        let (at, signed) = rest.split_first_chunk::<4>()?;
        Some(Self { pass: Uuid::from_bytes(*pass), at: u32::from_be_bytes(*at), signed: signed.try_into().ok()? })
    }

    /// Whether the phone with this key made it, and just now. The key is the point on the curve, 65 bytes long.
    pub fn check(&self, key: &[u8], now: DateTime<Utc>) -> Result<(), EntryDecision> {
        if UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key).verify(&message(self.pass, self.at), &self.signed).is_err() {
            return Err(unknown());
        }
        let age = now.timestamp() - i64::from(self.at);
        if age < -CLOCKS_DIFFER {
            return Err(EntryDecision::no("clock_wrong", "The clock of this phone is ahead. Set it to the network's time, or ask at the desk."));
        }
        if age > GOOD_FOR + CLOCKS_DIFFER {
            return Err(EntryDecision::no("code_old", "This code is old. Ask them to open it again."));
        }
        Ok(())
    }
}

pub fn unknown() -> EntryDecision {
    EntryDecision::no("unknown", "This is not one of our codes.")
}

pub fn ended() -> EntryDecision {
    EntryDecision::no("pass_ended", "This phone's code has ended. Ask them to open the app again, or look them up.")
}

pub fn used() -> EntryDecision {
    EntryDecision::no("code_used", "This code was used a moment ago. Wait for the next one.")
}

/// The same reader may read a code again this soon after the first time.
pub fn still_held(first: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    (now - first).num_seconds() <= STILL_HELD
}

/// What a door without its link remembers, so that a code opens it once.
#[derive(Debug, Default)]
pub struct Seen(HashMap<(Uuid, u32), DateTime<Utc>>);

impl Seen {
    /// Whether this code may still open this door.
    pub fn may(&mut self, code: &PhoneCode, now: DateTime<Utc>) -> bool {
        // An older one is refused for its age.
        self.0.retain(|_, first| (now - *first).num_seconds() <= GOOD_FOR + 2 * CLOCKS_DIFFER);
        still_held(*self.0.entry((code.pass, code.at)).or_insert(now), now)
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

    use super::*;

    use crate::access::{self, AllowList, Hold, Hours, Listed, decide_offline};

    struct Phone(EcdsaKeyPair);

    impl Phone {
        fn new() -> Self {
            let random = SystemRandom::new();
            let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).unwrap();
            Self(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, made.as_ref(), &random).unwrap())
        }
        fn key(&self) -> Vec<u8> {
            self.0.public_key().as_ref().to_vec()
        }
        fn show(&self, pass: Uuid, at: DateTime<Utc>) -> String {
            let at = at.timestamp() as u32;
            let signed = self.0.sign(&SystemRandom::new(), &message(pass, at)).unwrap();
            write(pass, at, signed.as_ref().try_into().unwrap())
        }
    }

    #[test]
    fn a_code_is_good_for_half_a_minute_and_from_one_phone() {
        let (phone, other, pass, now) = (Phone::new(), Phone::new(), Uuid::new_v4(), Utc::now());
        let text = phone.show(pass, now);
        assert_eq!(text.len(), 138);
        assert!(text.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()), "the small kind of square takes only these");
        let code = PhoneCode::read(&text).unwrap();
        assert_eq!(PhoneCode::read(&text.to_lowercase()).as_ref(), Some(&code));
        let says = |key: &[u8], after| code.check(key, now + Duration::seconds(after)).map_err(|no| no.reason);
        assert_eq!(says(&phone.key(), 45), Ok(()));
        assert_eq!(says(&phone.key(), 52), Err("code_old".into()));
        assert_eq!(says(&phone.key(), -22), Err("clock_wrong".into()));
        assert_eq!(says(&other.key(), 0), Err("unknown".into()));
        assert_eq!(says(&[], 0), Err("unknown".into()));
    }

    #[test]
    fn a_changed_code_is_nobodys() {
        let (phone, now) = (Phone::new(), Utc::now());
        let text = phone.show(Uuid::new_v4(), now);
        for place in [5, 30, 60, 130] {
            let mut changed = text.clone().into_bytes();
            changed[place] = if changed[place] == b'A' { b'B' } else { b'A' };
            let code = PhoneCode::read(std::str::from_utf8(&changed).unwrap()).unwrap();
            assert_eq!(code.check(&phone.key(), now).unwrap_err().reason, "unknown", "{place}");
        }
        for junk in ["", "HB2", "TW1000007", "HB2\u{e9}", &text[..120], &format!("{text}AA")] {
            assert_eq!(PhoneCode::read(junk), None, "{junk}");
        }
    }

    #[test]
    fn a_door_without_its_link_opens_for_a_phone_without_a_network() {
        let (phone, other, pass, who, now) = (Phone::new(), Phone::new(), Uuid::new_v4(), Uuid::new_v4(), Utc::now());
        let hours = vec![Hours { days: (1..=7).collect(), opens: 0, closes: 1440 }];
        let hold = Hold { plan: "Gold".into(), from: "2020-01-01".parse().unwrap(), to: None, frozen: false, freezes: vec![], hours };
        let list = AllowList {
            club: Uuid::new_v4(),
            time_zone: "America/New_York".into(),
            issued_at: now,
            good_until: now + Duration::hours(24),
            code_seconds: 30,
            salt: "x".into(),
            people: vec![Listed {
                id: who,
                cards: vec![],
                phones: vec![access::Phone { pass, key: hex::encode(phone.key()), until: now + Duration::hours(2) }],
                holds: vec![hold],
            }],
        };
        let mut seen = Seen::default();
        let mut ask = |text: &str, after| {
            let (person, decision) = decide_offline(&list, &[], &mut seen, text, now + Duration::seconds(after));
            (person, decision.reason)
        };
        let text = phone.show(pass, now);
        assert_eq!(ask(&text, 0), (Some(who), "ok".into()));
        assert_eq!(ask(&text, 20), (Some(who), "code_used".into()));
        assert_eq!(ask(&other.show(pass, now), 0), (None, "unknown".into()));
        assert_eq!(ask(&phone.show(Uuid::new_v4(), now), 0), (None, "not_on_list".into()));
        assert_eq!(ask(&phone.show(pass, now + Duration::seconds(30)), 30), (Some(who), "ok".into()));
        let late = now + Duration::hours(2);
        assert_eq!(ask(&phone.show(pass, late), 7200), (Some(who), "pass_ended".into()), "the list is good for longer than this phone");
    }

    #[test]
    fn a_door_alone_takes_a_code_once() {
        let (phone, pass, now) = (Phone::new(), Uuid::new_v4(), Utc::now());
        let code = PhoneCode::read(&phone.show(pass, now)).unwrap();
        let next = PhoneCode::read(&phone.show(pass, now + Duration::seconds(NEW_EVERY))).unwrap();
        let mut seen = Seen::default();
        let at = |s| now + Duration::seconds(s);
        assert!(seen.may(&code, at(1)) && seen.may(&code, at(4)), "the phone was held still");
        assert!(!seen.may(&code, at(12)), "a picture of it, sent to a friend");
        assert!(seen.may(&next, at(16)));
        assert!(!seen.may(&code, at(40)));
    }
}
