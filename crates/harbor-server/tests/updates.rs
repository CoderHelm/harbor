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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_day_a_release_was_signed_is_told(pool: PgPool) {
    let app = app(pool);
    let settings = with_person(&app, &["settings.manage"]).await;
    // An updater from before this field wrote none.
    for (signed, told) in [(r#","signed":"2030-01-31""#, Some("2030-01-31")), ("", None)] {
        let status = format!(r#"{{"state":"available","latest":{{"version":"v1.2.0","leads":false{signed}}}}}"#);
        app.files.put("updates/status.json", status.into_bytes()).await.unwrap();
        let r = settings.get("/v1/updates").await;
        assert_eq!((r.status, r.body["latest"]["signed"].as_str()), (StatusCode::OK, told), "{}", r.body);
    }
}
