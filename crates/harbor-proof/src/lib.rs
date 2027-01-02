//! Proves from outside that Harbor takes and gives back the right money, once. The real program
//! runs against a real database and a stand-in provider, and afterwards three books are held
//! against each other: the provider's, Harbor's, and what the payers agreed to.

pub mod again;
mod allowed;
pub mod asks;
pub mod bank;
pub mod beside;
pub mod by_itself;
pub mod carried;
pub mod checks;
pub mod cloud;
pub mod company;
pub mod fee;
pub mod file_parts;
pub mod files;
mod history;
pub mod link;
pub mod many;
pub mod old;
pub mod page;
pub mod parts;
pub mod payouts;
pub mod person;
pub mod places;
pub mod plain;
pub mod programs;
pub mod random;
pub mod reader;
pub mod relay;
pub mod restored;
pub mod rights;
pub mod settled;
pub mod shared;
pub mod stands;
pub mod steps;
pub mod stopped;
pub mod stripe;
pub mod teams;
pub mod unbilled;
pub mod unread;
pub mod update;
pub mod while_asked;
pub mod world;
pub mod written_off;

use serde::{Deserialize, Serialize};

/// Where the provider sends its notices, and the key it signs them with.
#[derive(Clone, Serialize, Deserialize)]
pub struct Deliver {
    /// How often each notice is sent.
    pub times: u32,
    /// The newest first.
    pub backwards: bool,
    /// All in the same moment, so that none waits for the answer to another.
    #[serde(default)]
    pub together: bool,
    pub url: String,
    pub key: String,
    /// In the shape of Stripe. The key is taken as it is written then, and not as hex.
    pub stripe: bool,
    /// Only the notices of this event. The others go on waiting.
    #[serde(default)]
    pub only: Option<String>,
    /// Only what happened in this account at the provider.
    #[serde(default)]
    pub of: Option<String>,
    /// Nothing that happened in these, whose notices go somewhere else.
    #[serde(default)]
    pub not_of: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delivered {
    pub event: String,
    /// What Harbor answered. 0 when it did not.
    pub status: u16,
}
