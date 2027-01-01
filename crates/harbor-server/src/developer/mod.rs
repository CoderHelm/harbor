//! Harbor in somebody else's website or app: public data with a publishable key, members with
//! their own sign-in, and nothing that staff can do. See docs/spec/11-developers.md.

pub mod apps;
pub mod bills;
pub mod classes;
pub mod demo;
pub mod describe;
pub mod door;
pub mod elements;
pub mod limits;
pub mod mail;
pub mod me;
pub mod memberships;
pub mod mine;
pub mod oauth;
pub mod open;
mod page;
pub mod papers;
pub mod parts;
pub mod public;
pub mod sample;
pub mod shelf;
pub mod signed_in;

use sqlx::PgPool;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::app::App;
use crate::error::Result;

/// The documented routes.
pub fn routes(api: OpenApiRouter<App>) -> OpenApiRouter<App> {
    api.routes(routes!(apps::list, apps::create))
        .routes(routes!(apps::update, apps::end))
        .routes(routes!(signed_in::list, signed_in::end))
        .routes(routes!(public::clubs))
        .routes(routes!(public::plans))
        .routes(routes!(public::schedule))
        .routes(routes!(oauth::authorize))
        .routes(routes!(oauth::token))
        .routes(routes!(oauth::revoke))
        .routes(routes!(me::read, me::update))
        .routes(routes!(me::household))
        .routes(routes!(mine::entry_code))
        .routes(routes!(mine::messages))
        .routes(routes!(me::sessions))
        .routes(routes!(me::end_session))
        .routes(routes!(classes::clubs))
        .routes(routes!(classes::club_day))
        .routes(routes!(classes::list))
        .routes(routes!(classes::cover))
        .routes(routes!(classes::usual))
        .routes(routes!(me::bookings, me::book))
        .routes(routes!(me::cancel_booking))
        .routes(routes!(me::documents))
        .routes(routes!(papers::signed))
        .routes(routes!(papers::file))
        .routes(routes!(me::sign_link))
        .routes(routes!(me::balance))
        .routes(routes!(me::receipts))
        .routes(routes!(bills::bill))
        .routes(routes!(me::payment_page))
        .routes(routes!(memberships::list, memberships::join))
        .routes(routes!(memberships::quote))
        .routes(routes!(memberships::options))
        .routes(routes!(memberships::preview))
        .routes(routes!(memberships::change))
}

/// Pages for people rather than programs, which the description leaves out.
pub fn pages(router: axum::Router<App>, spec: std::sync::Arc<utoipa::openapi::OpenApi>) -> axum::Router<App> {
    use axum::routing::{get, post};
    let file = spec.clone();
    router
        .route("/v1/oauth/email", post(oauth::email))
        .route("/v1/oauth/code", post(oauth::code))
        .route("/v1/oauth/person", post(oauth::person))
        .route("/v1/reference", get(move || describe::reference(spec.clone())))
        .route("/v1/openapi.json", get(move || describe::file(file.clone())))
        .route("/v1/pages/{file}", get(page::file))
        .route("/elements/{file}", get(elements::file))
}

/// Clears what is no longer needed.
pub async fn tidy(pool: &PgPool) -> Result<()> {
    for sql in [
        "DELETE FROM members.attempt WHERE expires_at < now() - interval '1 hour'",
        "DELETE FROM members.rate WHERE starts_at < now() - interval '1 day'",
        "DELETE FROM members.token t USING members.session s WHERE s.id = t.session_id
           AND ((t.kind = 'access' AND t.expires_at < now()) OR s.expires_at < now() OR s.ended_at < now() - interval '7 days')",
        // A code nobody came to collect.
        "DELETE FROM members.session WHERE code_used_at IS NULL AND code_expires_at < now() - interval '1 day'",
    ] {
        sqlx::query(sql).execute(pool).await?;
    }
    Ok(())
}
