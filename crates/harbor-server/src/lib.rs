//! Harbor: the API, the back office, imports, exports and the command line.

/// The release this program is from. A program built by hand says which code it was built from.
pub fn version() -> String {
    std::env::var("HARBOR_VERSION").unwrap_or_else(|_| format!("v{}", env!("CARGO_PKG_VERSION")))
}

pub mod billing;

pub mod app;
pub mod asking;
pub mod auth;
#[cfg(feature = "aws")]
pub mod aws;
pub mod blocks;
pub mod bulk;
pub mod catalog;
pub mod change;
pub mod club_find;
pub mod club_sets;
pub mod companies;
pub mod company_find;
pub mod content;
pub mod copy;
pub mod db;
pub mod demo;
pub mod demo_memberships;
pub mod demo_staff;
pub mod directory;
pub mod error;
pub mod events;
pub mod export;
pub mod family;
pub mod files;
pub mod hosted;
pub mod imports;
pub mod keys;
pub mod list_export;
pub mod list_kinds;
pub mod lists;
pub mod long_jobs;
pub mod mail;
pub mod mapping;
pub mod memberships;
pub mod merge;
pub mod moves;
pub mod moving_payments;
pub mod overview;
pub mod people;
pub mod people_find;
pub mod plan_find;
pub mod plans;
pub mod providers;
pub mod ready;
pub mod regions;
pub mod reports;
pub mod schedule;
pub mod sealed;
pub mod sign_in_rule;
pub mod signin;
pub mod staff;
pub mod staff_find;
pub mod updates;
pub mod views;
pub mod watch;
pub mod web;
pub mod zones;
