//! Prints of what an old system would bring an erased person back with. Made with a key only this Harbor has.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use sqlx::PgConnection;
use uuid::Uuid;

/// The key, made when it is first needed.
async fn key(db: &mut PgConnection) -> sqlx::Result<Vec<u8>> {
    let new: Vec<u8> = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()].iter().flat_map(|u| u.into_bytes()).collect();
    let new = <Sha256 as sha2::Digest>::digest(&new).to_vec();
    sqlx::query("INSERT INTO privacy.print_key (secret) VALUES ($1) ON CONFLICT DO NOTHING").bind(new).execute(&mut *db).await?;
    sqlx::query_scalar("SELECT secret FROM privacy.print_key").fetch_one(db).await
}

fn print(key: &[u8], kind: &str, what: &str) -> Vec<u8> {
    #[allow(clippy::expect_used)]
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("a key of any length works");
    mac.update(kind.as_bytes());
    mac.update(b"\n");
    mac.update(what.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// One thing a person can be known by again.
pub enum Trace<'a> {
    OldId { system: &'a str, value: &'a str },
    Email(&'a str),
    Phone(&'a str),
    Name { first: &'a str, last: &'a str, born: &'a str },
}

impl Trace<'_> {
    fn kind(&self) -> &'static str {
        match self {
            Trace::OldId { .. } => "old_id",
            Trace::Email(_) => "email",
            Trace::Phone(_) => "phone",
            Trace::Name { .. } => "name",
        }
    }

    fn text(&self) -> Option<String> {
        let text = match self {
            Trace::OldId { system, value } => format!("{}\n{}", plain(system), value.trim()),
            Trace::Email(value) => plain(value),
            // The last digits, so that a number is the same with and without its country.
            Trace::Phone(value) => {
                let digits: Vec<char> = value.chars().filter(char::is_ascii_digit).collect();
                if digits.len() < 7 {
                    return None;
                }
                digits[digits.len().saturating_sub(9)..].iter().collect()
            }
            Trace::Name { first, last, born } => format!("{}\n{}\n{}", plain(first), plain(last), born.trim()),
        };
        (!text.trim().is_empty()).then_some(text)
    }
}

/// Keeps the prints of these people. Called before they are erased, in the same transaction.
pub async fn keep(db: &mut PgConnection, erasure: Uuid, ids: &[Uuid]) -> sqlx::Result<()> {
    let key = key(db).await?;
    let old: Vec<(String, String)> = sqlx::query_as(
        "SELECT system, value FROM people.person_external_ref WHERE person_id = ANY($1)
         UNION SELECT source, source_key FROM platform.import_record WHERE file = 'people' AND target_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let reach: Vec<(String, String)> =
        sqlx::query_as("SELECT DISTINCT kind, value FROM people.person_contact WHERE person_id = ANY($1) AND kind IN ('email', 'phone') AND value IS NOT NULL")
            .bind(ids)
            .fetch_all(&mut *db)
            .await?;
    let names: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT DISTINCT first_name, last_name, birth_date::text FROM people.person WHERE id = ANY($1) AND birth_date IS NOT NULL AND erased_at IS NULL",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let known = old
        .iter()
        .map(|(system, value)| Trace::OldId { system, value })
        .chain(reach.iter().map(|(kind, value)| if kind == "email" { Trace::Email(value) } else { Trace::Phone(value) }))
        .chain(names.iter().map(|(first, last, born)| Trace::Name { first, last, born }));
    for k in known {
        let Some(text) = k.text() else { continue };
        sqlx::query("INSERT INTO privacy.print (print, erasure_id, kind) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(print(&key, k.kind(), &text))
            .bind(erasure)
            .bind(k.kind())
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

/// Knows erased people again by their prints. Empty when nobody was erased, so that an import costs nothing more.
pub struct Erased {
    key: Vec<u8>,
    prints: std::collections::HashSet<Vec<u8>>,
}

impl Erased {
    pub async fn read(db: &mut PgConnection) -> sqlx::Result<Self> {
        let prints: Vec<Vec<u8>> = sqlx::query_scalar("SELECT DISTINCT print FROM privacy.print").fetch_all(&mut *db).await?;
        let key: Option<Vec<u8>> = sqlx::query_scalar("SELECT secret FROM privacy.print_key").fetch_optional(db).await?;
        Ok(Self { key: key.unwrap_or_default(), prints: prints.into_iter().collect() })
    }

    pub fn is_empty(&self) -> bool {
        self.prints.is_empty()
    }

    pub fn knows(&self, known: &Trace<'_>) -> bool {
        !self.prints.is_empty() && known.text().is_some_and(|text| self.prints.contains(&print(&self.key, known.kind(), &text)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_known_again_however_it_is_written() {
        let same = |a: Trace<'_>, b: Trace<'_>| a.text() == b.text();
        assert!(same(Trace::Email(" Dana@Example.com "), Trace::Email("dana@example.com")));
        assert!(same(Trace::Phone("+1 (555) 010-7788"), Trace::Phone("555 010 7788")));
        assert!(same(
            Trace::Name { first: "Dana", last: "Saltmarsh  Reed", born: "1980-01-02" },
            Trace::Name { first: "DANA", last: "saltmarsh reed", born: "1980-01-02" }
        ));
        assert!(!same(Trace::OldId { system: "old", value: "1" }, Trace::OldId { system: "other", value: "1" }));
        assert!(Trace::Phone("112").text().is_none() && Trace::Email(" ").text().is_none());
        assert_ne!(print(b"k", "email", "a"), print(b"l", "email", "a"));
        assert_ne!(print(b"k", "email", "a"), print(b"k", "phone", "a"));
    }
}
