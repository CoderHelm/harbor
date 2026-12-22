use axum::Json;
use axum::extract::{Path, State};
use uuid::Uuid;

use super::{VersionView, by_code, drafts, read::versions, seen};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Problem, Result};

/// Every version of a record, newest first, each with what differs from the one before in plain words.
#[utoipa::path(get, path = "/v1/content/{id}/history", operation_id = "readContentHistory", tag = "Content", params(("id" = Uuid, Path)),
    responses((status = 200, body = [VersionView]), (status = 404, body = Problem)))]
pub async fn history(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<VersionView>>> {
    drafts(&caller)?;
    let mut db = app.pool.acquire().await?;
    seen(&mut db, &caller, id).await?;
    let kinds = by_code(&mut db).await?;
    Ok(Json(versions(&mut db, &kinds, id).await?))
}
