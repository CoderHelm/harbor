//! Two systems side by side: who may charge a payer, how that changes hands, and what stops it.
//! Nothing here reads or writes. The caller saves each answer before it acts on the next one.

pub mod back;
pub mod books;
pub mod days;
pub mod handover;
pub mod pretend;
pub mod sight;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

/// Who runs something, by the words of `platform.run_by`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Harbor.
    Here,
    /// The other system.
    There,
}
