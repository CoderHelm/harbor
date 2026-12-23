//! How many requests one caller may make. Counted in the database, since there can be many
//! copies of this program at once.

use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, HeaderValue};
use sqlx::PgPool;

use crate::auth;
use crate::error::{Error, Problem, Result};

pub struct Limit {
    pub name: &'static str,
    pub most: i32,
    pub seconds: i32,
}

/// One publishable key from one address.
pub const SITE: Limit = Limit { name: "site", most: 120, seconds: 60 };
/// One publishable key, all its visitors together.
pub const KEY: Limit = Limit { name: "key", most: 6000, seconds: 60 };
pub const MEMBER: Limit = Limit { name: "member", most: 120, seconds: 60 };
/// Anything about signing in, from one address.
pub const SIGN_IN: Limit = Limit { name: "sign-in", most: 60, seconds: 60 };
/// Codes sent: from one address, for one email from one address, and for one email.
pub const CODES: Limit = Limit { name: "codes", most: 30, seconds: 3600 };
pub const CODES_HERE: Limit = Limit { name: "codes-here", most: 5, seconds: 900 };
pub const CODES_EMAIL: Limit = Limit { name: "codes-email", most: 20, seconds: 3600 };
/// Passwords tried, counted the same way and apart from codes, so that trying them never stops a code.
pub const PASSWORDS: Limit = Limit { name: "passwords", most: 30, seconds: 3600 };
pub const PASSWORDS_HERE: Limit = Limit { name: "passwords-here", most: 5, seconds: 900 };
pub const PASSWORDS_EMAIL: Limit = Limit { name: "passwords-email", most: 20, seconds: 3600 };
/// Changes to the contacts of members by one caller. Over it nobody is stopped, and administrators are told.
pub const CONTACTS: Limit = Limit { name: "contacts", most: 30, seconds: 3600 };
/// Looks for somebody who may be here already, by one caller, so that nobody tries out a list of emails or phones.
pub const ALIKE: Limit = Limit { name: "alike", most: 120, seconds: 3600 };

/// Where a caller stands.
#[derive(Clone, Copy)]
pub struct Standing {
    name: &'static str,
    most: i32,
    seconds: i32,
    left: i32,
    resets: i32,
}

/// Where the count is left for the answer's headers.
#[derive(Clone, Default)]
pub struct Slot(Arc<Mutex<Option<Standing>>>);

impl Slot {
    fn set(&self, standing: Standing) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(standing);
        }
    }

    /// The `RateLimit` fields of the IETF draft, and `Retry-After` for whoever is over.
    pub fn write(&self, headers: &mut HeaderMap, refused: bool) {
        let Some(s) = self.0.lock().ok().and_then(|s| *s) else { return };
        let mut put = |name: &'static str, value: String| {
            if let Ok(value) = HeaderValue::from_str(&value) {
                headers.insert(name, value);
            }
        };
        put("ratelimit-policy", format!("\"{}\";q={};w={}", s.name, s.most, s.seconds));
        put("ratelimit", format!("\"{}\";r={};t={}", s.name, s.left, s.resets));
        if refused {
            put("retry-after", s.resets.to_string());
        }
    }
}

/// Counts one more, and says how many there are and in how many seconds the count begins again.
async fn another(pool: &PgPool, limit: &Limit, who: &str) -> Result<(i32, i32)> {
    // Hashed, so no address or email is kept.
    let bucket = format!("{}:{}", limit.name, auth::hash(who));
    Ok(sqlx::query_as(
        "INSERT INTO members.rate AS r (bucket, starts_at, n) VALUES ($1, to_timestamp(floor(extract(epoch FROM now()) / $2) * $2), 1)
         ON CONFLICT (bucket, starts_at) DO UPDATE SET n = r.n + 1
         RETURNING n, greatest(1, ceil(extract(epoch FROM r.starts_at) + $2 - extract(epoch FROM now())))::int",
    )
    .bind(&bucket)
    .bind(limit.seconds)
    .fetch_one(pool)
    .await?)
}

/// Counts one more without refusing anything.
pub async fn add(pool: &PgPool, limit: &Limit, who: &str) -> Result<i32> {
    Ok(another(pool, limit, who).await?.0)
}

/// Counts one request, and refuses it when it is over the limit.
pub async fn count(pool: &PgPool, slot: Option<&Slot>, limit: &Limit, who: &str) -> Result<()> {
    let (n, resets) = another(pool, limit, who).await?;
    if let Some(slot) = slot {
        slot.set(Standing { name: limit.name, most: limit.most, seconds: limit.seconds, left: (limit.most - n).max(0), resets });
    }
    if n > limit.most {
        return Err(Error::Told(Box::new(Problem {
            kind: "too_many".into(),
            status: 429,
            detail: format!("Too many requests. Try again in {resets} seconds."),
            field: None,
        })));
    }
    Ok(())
}
