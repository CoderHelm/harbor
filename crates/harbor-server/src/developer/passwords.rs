//! Passwords, for clubs that want them. Off until somebody turns them on.

use std::sync::{Arc, LazyLock};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::parts::Later;
use crate::error::{Error, Result};

/// Each one takes 19 MiB for a moment.
static AT_ONCE: Semaphore = Semaphore::const_new(4);
/// Compared with when nobody has a password, so that this takes just as long.
static NOBODY: LazyLock<String> = LazyLock::new(|| make(&crate::auth::secret()).unwrap_or_default());

/// The system the club comes from, which still knows its members' passwords. Asked a few times at most for each
/// member, and never again once it said yes. Whoever writes one never keeps the password and never writes it to a log.
pub trait OldSystem: Send + Sync {
    /// Whose email and password these are, out of these people. None when they are wrong.
    fn who<'a>(&'a self, email: &'a str, password: &'a str, people: &'a [Uuid]) -> Later<'a, Option<Uuid>>;
}
pub type Old = Arc<dyn OldSystem>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Alone,
    /// A code by email comes after it.
    WithCode,
}

impl Mode {
    pub fn read(text: &str) -> Mode {
        match text {
            "alone" => Mode::Alone,
            "with_code" => Mode::WithCode,
            _ => Mode::Off,
        }
    }

    /// NIST SP 800-63B-4: 15 when it stands alone, 8 with a second step.
    fn least(self) -> usize {
        if self == Mode::WithCode { 8 } else { 15 }
    }
}

fn make(password: &str) -> Result<String> {
    // Argon2id with 19 MiB, two passes and one lane, as OWASP advises.
    Argon2::default().hash_password(password.as_bytes()).map(|h| h.to_string()).map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))
}

async fn apart<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let _turn = AT_ONCE.acquire().await.map_err(|e| Error::Broken(e.into()))?;
    tokio::task::spawn_blocking(work).await.map_err(|e| Error::Broken(e.into()))
}

pub async fn hash(password: &str) -> Result<String> {
    let password = password.to_string();
    apart(move || make(&password)).await?
}

/// Which of these hashes the password fits.
pub async fn fitting(password: &str, hashes: Vec<(Uuid, String)>) -> Result<Vec<Uuid>> {
    let password = password.to_string();
    apart(move || {
        let fits = |hash: &str| PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok());
        if hashes.is_empty() {
            fits(&NOBODY);
        }
        hashes.iter().filter(|h| fits(&h.1)).map(|h| h.0).collect()
    })
    .await
}

/// Why a password is not taken. `about` are words somebody else could guess, such as the member's name.
pub fn weak(password: &str, mode: Mode, about: &[&str]) -> Option<String> {
    let n = password.chars().count();
    if n < mode.least() {
        return Some(format!("Use at least {} characters. A few words in a row are easy to remember.", mode.least()));
    }
    if n > 200 {
        return Some("Use up to 200 characters.".into());
    }
    let about: Vec<&str> = about.iter().flat_map(|a| a.split(|c: char| !c.is_alphanumeric())).filter(|a| a.len() > 2).collect();
    // With a code after it, eight characters nobody would try are enough, and they never count as three.
    let least = if mode == Mode::WithCode { zxcvbn::Score::Two } else { zxcvbn::Score::Three };
    // Words others could guess add nothing, however often they are repeated.
    let rest = about.iter().fold(password.to_lowercase(), |rest, word| rest.replace(&word.to_lowercase(), ""));
    let easy = |text: &str| zxcvbn::zxcvbn(text, &about).score() < least;
    (easy(password) || easy(&rest))
        .then(|| "That is easy to guess, or on a list of passwords that were stolen elsewhere. Try a few words that do not belong together.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_that_others_would_try_is_refused() {
        let about = ["ada@example.com", "Ada Moss", "Tidewater"];
        let file = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/passwords.txt")).unwrap();
        let listed = |kind: &str| -> Vec<&str> { file.lines().filter_map(|l| l.split_once(' ')).filter(|l| l.0 == kind).map(|l| l.1).collect() };
        let (never, not_alone, with_code, alone) = (listed("never"), listed("not_alone"), listed("with_code"), listed("alone"));
        assert_eq!((never.len(), not_alone.len(), with_code.len(), alone.len()), (5, 6, 1, 3));
        for bad in never.iter().chain(&not_alone).chain(&with_code) {
            assert!(weak(bad, Mode::Alone, &about).is_some(), "{bad}");
        }
        for bad in &never {
            assert!(weak(bad, Mode::WithCode, &about).is_some(), "{bad}");
        }
        for good in &with_code {
            assert_eq!(weak(good, Mode::WithCode, &about), None, "{good}");
        }
        for good in &alone {
            assert_eq!(weak(good, Mode::Alone, &about), None, "{good}");
        }
        assert!(weak(&crate::auth::secret().repeat(5), Mode::Alone, &about).is_some(), "more than 200 characters");
    }

    #[test]
    fn a_hash_says_how_it_was_made() {
        let password = crate::auth::secret();
        let hash = make(&password).unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{hash}");
        assert_ne!(hash, make(&password).unwrap());
    }
}
