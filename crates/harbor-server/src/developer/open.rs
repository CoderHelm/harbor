//! Whether members can sign in here at all. It is off until somebody switches it on, and until then the routes for
//! members answer like an address Harbor does not have.

use super::door;
use crate::app::App;
use crate::error::Result;

/// The routes a member, or an app on their behalf, comes to.
pub fn is_for_members(path: &str) -> bool {
    let under = |area: &str| path.strip_prefix(area).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    under("/v1/me") || under("/v1/oauth") || path == door::ABOUT
}

/// Passkeys and tokens are tied to the members' address. When that is another one than staff confirmed, nobody signs in
/// until they have confirmed the new one.
pub async fn is_on(app: &App) -> Result<bool> {
    let Some(here) = app.members.as_deref() else { return Ok(false) };
    Ok(sqlx::query_scalar("SELECT open AND address IS NOT DISTINCT FROM $1 FROM members.setting").bind(here).fetch_one(&app.pool).await?)
}
