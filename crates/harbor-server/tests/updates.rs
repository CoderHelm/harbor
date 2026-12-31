//! What the page about updates is told.
#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{app, with_person};
use sqlx::PgPool;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_check_that_failed_is_told_apart_from_an_update_that_did(pool: PgPool) {
    let app = app(pool);
    let settings = with_person(&app, &["settings.manage"]).await;
    let written = [
        (r#"{"state":"current","detail":"HTTP Error 503","look_failed":true}"#, true),
        (r#"{"state":"available","detail":"This update would replace Database","look_failed":false}"#, false),
        // What an updater from before this field has written.
        (r#"{"state":"taken_back","detail":"It was taken back"}"#, false),
    ];
    for (status, failed) in written {
        app.files.put("updates/status.json", status.as_bytes().to_vec()).await.unwrap();
        let r = settings.get("/v1/updates").await;
        assert_eq!((r.status, r.body["look_failed"].as_bool()), (StatusCode::OK, Some(failed)), "{}", r.body);
    }
}
