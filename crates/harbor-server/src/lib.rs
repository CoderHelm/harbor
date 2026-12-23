//! Harbor: the API, the back office, imports, exports and the command line.

/// The release this program is from. A program built by hand says which code it was built from.
pub fn version() -> String {
    std::env::var("HARBOR_VERSION").unwrap_or_else(|_| format!("v{}", env!("CARGO_PKG_VERSION")))
}

pub mod access;
pub mod address;
pub mod adults;
pub mod app;
pub mod auth;
#[cfg(feature = "aws")]
pub mod aws;
pub mod billing;
pub mod blocks;
pub mod catalog;
pub mod change;
pub mod companies;
pub mod content;
pub mod copy;
pub mod db;
pub mod demo;
pub mod demo_desk;
pub mod demo_memberships;
pub mod demo_staff;
pub mod desk;
pub mod developer;
pub mod directory;
pub mod documents;
pub mod error;
pub mod events;
pub mod export;
pub mod family;
pub mod files;
pub mod hosted;
pub mod imports;
pub mod keeping;
pub mod keys;
pub mod machines;
pub mod mail;
pub mod mapping;
pub mod memberships;
pub mod merge;
pub mod messages;
pub mod moves;
pub mod moving_payments;
pub mod outside;
pub mod overview;
pub mod pdf;
pub mod people;
pub mod plans;
pub mod providers;
pub mod routing;
pub mod sales;
pub mod schedule;
pub mod seal;
pub mod sealed;
pub mod signin;
pub mod signing;
pub mod staff;
pub mod stock;
pub mod tender;
pub mod texts;
pub mod till;
pub mod updates;
pub mod web;
pub mod webhooks;
