//! What each of Harbor's functions may do with files on AWS. `rights.mjs` reads it from the template a release is built with.

use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::world::setting;

#[derive(Deserialize)]
struct Rule {
    allow: bool,
    actions: Vec<String>,
    places: Vec<String>,
}

#[derive(Deserialize)]
struct Function {
    /// Its own role, the limit of every role, and the way out of the network. All of them have to allow it.
    each: Vec<Vec<Rule>>,
    /// What the buckets refuse to everybody.
    refusals: Vec<Rule>,
}

#[derive(Deserialize)]
pub(crate) struct Allowed(HashMap<String, Function>);

/// Whether a word fits a pattern of AWS, where a star stands for anything and a question mark for one letter.
fn fits(pattern: &[u8], word: &[u8]) -> bool {
    match (pattern.split_first(), word.split_first()) {
        (None, None) => true,
        (Some((b'*', rest)), _) => (0..=word.len()).any(|n| fits(rest, &word[n..])),
        (Some((b'?', rest)), Some((_, left))) => fits(rest, left),
        (Some((p, rest)), Some((w, left))) => p == w && fits(rest, left),
        _ => false,
    }
}

impl Rule {
    fn covers(&self, action: &str, place: &str) -> bool {
        self.actions.iter().any(|a| fits(a.as_bytes(), action.as_bytes())) && self.places.iter().any(|p| fits(p.as_bytes(), place.as_bytes()))
    }
}

impl Allowed {
    pub(crate) fn read() -> Result<Self> {
        let path = setting("PROOF_RIGHTS")?;
        let text = std::fs::read(&path).with_context(|| format!("reading {path}"))?;
        serde_json::from_slice(&text).context("the rights of the functions")
    }

    /// `place` is `files/jobs/1.json` for a file and `files` for the bucket it is in.
    pub(crate) fn may(&self, role: &str, action: &str, place: &str) -> bool {
        let Some(f) = self.0.get(role) else { return false };
        let refused = f.refusals.iter().chain(f.each.iter().flatten()).any(|r| !r.allow && r.covers(action, place));
        !refused && f.each.iter().all(|rules| rules.iter().any(|r| r.allow && r.covers(action, place)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Allowed {
        serde_json::from_value(serde_json::json!({ "api": {
            "each": [
                [{ "allow": true, "actions": ["s3:GetObject"], "places": ["files/moves/asked/*", "files/sent/*.mark"] }, { "allow": true, "actions": ["s3:*"], "places": ["kept/*"] }],
                [{ "allow": true, "actions": ["s3:GetObject", "s3:DeleteObject"], "places": ["files/*", "kept/*"] }],
            ],
            "refusals": [{ "allow": false, "actions": ["s3:DeleteObject"], "places": ["kept/*"] }],
        } }))
        .unwrap()
    }

    #[test]
    fn a_function_may_do_what_all_of_them_allow() {
        let all = some();
        assert!(all.may("api", "s3:GetObject", "files/moves/asked/1.json"));
        assert!(all.may("api", "s3:GetObject", "files/sent/1-1.mark"));
        assert!(!all.may("api", "s3:GetObject", "files/sent/1-1.json"));
        assert!(!all.may("api", "s3:GetObject", "files/moves/by-itself/1.json"));
        assert!(!all.may("api", "s3:PutObject", "files/moves/asked/1.json"));
        // The role allows it and the limit does not.
        assert!(!all.may("api", "s3:PutObject", "kept/1"));
        assert!(!all.may("worker", "s3:GetObject", "files/moves/asked/1.json"));
    }

    #[test]
    fn a_refusal_wins() {
        assert!(some().may("api", "s3:GetObject", "kept/1"));
        assert!(!some().may("api", "s3:DeleteObject", "kept/1"));
    }
}
