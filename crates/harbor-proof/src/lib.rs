//! Proves from outside that Harbor takes and gives back the right money, once. The real program
//! runs against a real database and a stand-in provider, and afterwards three books are held
//! against each other: the provider's, Harbor's, and what the payers agreed to.

pub mod bank;
pub mod beside;
pub mod checks;
pub mod cloud;
pub mod company;
mod history;
pub mod link;
pub mod old;
pub mod page;
pub mod person;
pub mod plain;
pub mod random;
pub mod reader;
pub mod relay;
pub mod steps;
pub mod stopped;
pub mod teams;
pub mod world;

use serde::{Deserialize, Serialize};

/// Where the provider sends its notices, and the key it signs them with.
#[derive(Clone, Serialize, Deserialize)]
pub struct Deliver {
    /// How often each notice is sent.
    pub times: u32,
    /// The newest first.
    pub backwards: bool,
    pub url: String,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delivered {
    pub event: String,
    /// What Harbor answered. 0 when it did not.
    pub status: u16,
}
