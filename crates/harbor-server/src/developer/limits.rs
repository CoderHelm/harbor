//! How many requests one caller may make. Counted in the database, since there can be many
//! copies of this program at once.

use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, HeaderValue};
use sqlx::{PgConnection, PgExecutor, PgPool};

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
/// Staff who begin to sign in from one address, and who come back to it. A company can send every club through one
/// address, so there is room for 1,000 people in a quarter of an hour and for a third of them in one minute.
pub const STAFF_BEGIN: [Limit; 2] = [Limit { name: "sign-in-begun", most: 300, seconds: 60 }, Limit { name: "sign-in-begun-long", most: 1500, seconds: 900 }];
pub const STAFF_BACK: [Limit; 2] = [Limit { name: "sign-in-back", most: 300, seconds: 60 }, Limit { name: "sign-in-back-long", most: 1500, seconds: 900 }];
/// One session that proves again who it is, or opens its locked screen.
pub const STAFF_AGAIN: [Limit; 1] = [Limit { name: "sign-in-again", most: 30, seconds: 600 }];
/// How often a page may ask how one trip ended.
pub const STAFF_TRIP: [Limit; 1] = [Limit { name: "sign-in-trip", most: 60, seconds: 600 }];
/// Refusals that name nobody: one line in Activity for each kind, address and hour.
pub const STAFF_REFUSED: Limit = Limit { name: "sign-in-refused", most: 1, seconds: 3600 };
/// Codes sent: from one address, for one email from one address, and for one email.
pub const CODES: Limit = Limit { name: "codes", most: 30, seconds: 3600 };
pub const CODES_HERE: Limit = Limit { name: "codes-here", most: 5, seconds: 900 };
pub const CODES_EMAIL: Limit = Limit { name: "codes-email", most: 20, seconds: 3600 };
/// Passwords tried, counted the same way and apart from codes, so that trying them never stops a code.
pub const PASSWORDS: Limit = Limit { name: "passwords", most: 30, seconds: 3600 };
pub const PASSWORDS_HERE: Limit = Limit { name: "passwords-here", most: 5, seconds: 900 };
pub const PASSWORDS_EMAIL: Limit = Limit { name: "passwords-email", most: 20, seconds: 3600 };

/// Phones that show their sign-in in the system before: from one address, for one name there, and all of them for one
/// connection. A club sends everybody on its wireless network through one address.
pub const HAND_OVER_HERE: Limit = Limit { name: "hand-over-here", most: 600, seconds: 3600 };
pub const HAND_OVER_NAME: Limit = Limit { name: "hand-over-name", most: 10, seconds: 3600 };
pub const HAND_OVER_ALL: Limit = Limit { name: "hand-over-all", most: 300, seconds: 60 };
/// Sign-ins from one address that the other system did not know, one after the other. One that it knows clears them.
pub const HAND_OVER_WRONG: Limit = Limit { name: "hand-over-wrong", most: 10, seconds: 900 };
/// Refusals that name nobody, written down for one app.
pub const HAND_OVER_NOTED: Limit = Limit { name: "hand-over-noted", most: 60, seconds: 3600 };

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

/// Counts one more, and gives how many there are now.
pub async fn another(pool: &PgPool, limit: &Limit, who: &str) -> Result<i32> {
    Ok(add(pool, limit, who).await?.0)
}

/// Whether no more fit, without counting one.
pub async fn is_full(pool: &PgPool, limit: &Limit, who: &str) -> Result<bool> {
    let n: Option<i32> =
        sqlx::query_scalar("SELECT n FROM members.rate WHERE bucket = $1 AND starts_at = to_timestamp(floor(extract(epoch FROM now()) / $2) * $2)")
            .bind(bucket(limit, who))
            .bind(limit.seconds)
            .fetch_optional(pool)
            .await?;
    Ok(n.unwrap_or_default() >= limit.most)
}

pub async fn clear(pool: &PgPool, limit: &Limit, who: &str) -> Result<()> {
    sqlx::query("DELETE FROM members.rate WHERE bucket = $1").bind(bucket(limit, who)).execute(pool).await?;
    Ok(())
}

/// Hashed, so no address or email is kept.
fn bucket(limit: &Limit, who: &str) -> String {
    format!("{}:{}", limit.name, auth::hash(who))
}

/// Counts one more. Gives how many there are now, and in how many seconds the count begins again.
async fn add(db: impl PgExecutor<'_>, limit: &Limit, who: &str) -> Result<(i32, i32)> {
    Ok(sqlx::query_as(
        "INSERT INTO members.rate AS r (bucket, starts_at, n) VALUES ($1, to_timestamp(floor(extract(epoch FROM now()) / $2) * $2), 1)
         ON CONFLICT (bucket, starts_at) DO UPDATE SET n = r.n + 1
         RETURNING n, greatest(1, ceil(extract(epoch FROM r.starts_at) + $2 - extract(epoch FROM now())))::int",
    )
    .bind(bucket(limit, who))
    .bind(limit.seconds)
    .fetch_one(db)
    .await?)
}

/// Counts one more against each limit. Gives the seconds to wait where one of them is full.
pub async fn full(db: &mut PgConnection, limits: &[Limit], who: &str) -> Result<Option<i32>> {
    for limit in limits {
        let (n, resets) = add(&mut *db, limit, who).await?;
        if n > limit.most {
            return Ok(Some(resets));
        }
    }
    Ok(None)
}

/// Counts one request, and refuses it when it is over the limit.
pub async fn count(pool: &PgPool, slot: Option<&Slot>, limit: &Limit, who: &str) -> Result<()> {
    let (n, resets) = add(pool, limit, who).await?;
    if let Some(slot) = slot {
        slot.set(Standing { name: limit.name, most: limit.most, seconds: limit.seconds, left: (limit.most - n).max(0), resets });
    }
    if n > limit.most {
        return Err(Error::Told(Box::new(Problem {
            kind: "too_many".into(),
            status: 429,
            detail: format!("Too many requests. Try again in {resets} seconds."),
            field: None,
            blocked_by: None,
        })));
    }
    Ok(())
}
