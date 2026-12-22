use axum::Json;
use axum::extract::{Path, State};
use uuid::Uuid;

use super::{VersionView, by_code, drafts, overlaps, read::versions};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

/// Every version of a record, newest first, each with what differs from the one before in plain words.
#[utoipa::path(get, path = "/v1/content/{id}/history", operation_id = "readContentHistory", tag = "Content", params(("id" = Uuid, Path)),
    responses((status = 200, body = [VersionView]), (status = 404, body = Problem)))]
pub async fn history(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<VersionView>>> {
    let allowed = drafts(&caller)?;
    let mut db = app.pool.acquire().await?;
    let kinds = by_code(&mut db).await?;
    let found = versions(&mut db, &kinds, id).await?;
    match found.first() {
        None => {
            let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM catalog.item WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
            known.map(|_| Json(found)).ok_or_else(|| Error::not_found("record"))
        }
        Some(v) if !overlaps(&allowed, &harbor_core::content::clubs(&v.values)) => Err(Error::forbidden("This belongs to a club your role does not cover.")),
        Some(_) => Ok(Json(found)),
    }
}
