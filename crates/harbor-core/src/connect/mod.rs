//! Reading another system's database: what a recipe says, which questions may be asked, and
//! how the answers become files in the import format. Nothing here opens a connection.

mod propose;
mod recipe;
mod shape;
mod sql;

pub use propose::{Found, FoundColumn, propose};
pub use recipe::{Check, Clock, Engine, Fresh, Pull, Recipe};
pub use shape::{Shape, exact, moment};
pub use sql::Select;

#[cfg(test)]
mod tests;
