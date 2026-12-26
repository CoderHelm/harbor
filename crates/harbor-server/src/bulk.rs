//! What can be done to many rows of a list at once.

use axum::Json;

use crate::auth::Caller;
use crate::error::Result;

/// The names of what you may do to many rows. `export` is writing a list to a file.
#[utoipa::path(get, path = "/v1/bulk", operation_id = "listBulkActions", tag = "Lists", responses((status = 200, body = Vec<String>)))]
pub async fn list(caller: Caller) -> Result<Json<Vec<&'static str>>> {
    let may = caller.person().is_ok() && caller.clubs("export.read").is_ok();
    Ok(Json(may.then_some("export").into_iter().collect()))
}
