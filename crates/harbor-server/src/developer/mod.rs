//! Harbor in somebody else's website or app: public data with a publishable key, members with
//! their own sign-in, and nothing that staff can do. See docs/spec/11-developers.md.

pub mod apps;
pub mod bills;
pub mod classes;
pub mod demo;
pub mod describe;
pub mod door;
pub mod elements;
pub mod handed_over;
pub mod limits;
pub mod mail;
pub mod me;
pub mod memberships;
pub mod mine;
mod my_sign_in;
pub mod notice;
pub mod oauth;
pub mod open;
pub mod own_sign_in;
mod page;
pub mod papers;
pub mod parts;
mod passkeys;
pub mod passwords;
pub mod proof;
pub mod provider;
pub mod public;
pub mod sample;
pub mod settings;
pub mod shelf;
pub mod signed_in;
pub mod spaces;

use axum::extract::DefaultBodyLimit;
use sqlx::PgPool;
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;

use crate::app::App;
use crate::connected::{entry, mine as requests};
use crate::error::Result;
use crate::members_look;
use crate::schedule::coach_card;

/// The documented routes.
pub fn routes(api: OpenApiRouter<App>) -> OpenApiRouter<App> {
    api.routes(routes!(apps::list, apps::create))
        .routes(routes!(apps::update, apps::end))
        .routes(routes!(settings::read, settings::save))
        .routes(routes!(settings::app_proof, settings::save_app_proof))
        .routes(routes!(settings::make_secret))
        .routes(routes!(own_sign_in::show, own_sign_in::save, own_sign_in::remove).layer(DefaultBodyLimit::max(own_sign_in::MOST_BYTES)))
        .routes(routes!(own_sign_in::link))
        .routes(routes!(handed_over::list))
        .routes(routes!(handed_over::save))
        .routes(routes!(provider::list, provider::add))
        .routes(routes!(provider::remove))
        .routes(routes!(settings::email_changes))
        .routes(routes!(settings::settle))
        .routes(routes!(signed_in::list, signed_in::end))
        .routes(routes!(public::clubs))
        .routes(routes!(public::plans))
        .routes(routes!(public::schedule))
        .routes(routes!(oauth::authorize))
        .routes(routes!(oauth::token))
        .routes(routes!(oauth::revoke))
        .routes(routes!(oauth::about))
        .routes(routes!(me::read, me::update))
        .routes(routes!(me::household))
        .routes(routes!(mine::entry_code))
        .routes(routes!(mine::messages))
        .routes(routes!(me::sessions))
        .routes(routes!(me::end_session))
        .routes(routes!(classes::clubs))
        .routes(routes!(classes::club_day))
        .routes(routes!(members_look::mine))
        .routes(routes!(members_look::picture))
        .routes(routes!(coach_card::photo))
        .routes(routes!(classes::list))
        .routes(routes!(classes::cover))
        .routes(routes!(classes::fits))
        .routes(routes!(classes::usual))
        .routes(routes!(me::bookings, me::book))
        .routes(routes!(me::cancel_booking))
        .routes(routes!(requests::all))
        .routes(routes!(requests::one))
        .routes(routes!(entry::cards))
        .routes(routes!(me::visits))
        .routes(routes!(spaces::free))
        .routes(routes!(spaces::list, spaces::book))
        .routes(routes!(spaces::cancel))
        .routes(routes!(me::documents))
        .routes(routes!(papers::signed))
        .routes(routes!(papers::file))
        .routes(routes!(me::sign_link))
        .routes(routes!(me::balance))
        .routes(routes!(me::receipts))
        .routes(routes!(bills::bill))
        .routes(routes!(bills::file))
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
        .route("/v1/oauth/password", post(oauth::password))
        .route("/v1/oauth/passkey", post(oauth::passkey))
        .route("/v1/oauth/passkey/ask", post(oauth::passkey_ask))
        .route("/v1/oauth/go-on", post(oauth::carry_on))
        .route("/v1/oauth/provider", get(provider::go))
        .route("/v1/oauth/back", get(provider::back))
        .route("/v1/oauth/my-sign-in", get(my_sign_in::show).post(my_sign_in::act))
        .route("/v1/oauth/my-sign-in/ask", post(my_sign_in::ask))
        .route("/v1/oauth/not-me", get(notice::ask).post(notice::object))
        .route("/v1/reference", get(move |part| describe::reference(part, spec.clone())))
        .route("/v1/openapi.json", get(move || describe::file(file.clone())))
        .route("/v1/pages/{file}", get(page::file))
        .route("/elements/{file}", get(elements::file))
}

/// Clears what is no longer needed.
pub async fn tidy(pool: &PgPool) -> Result<()> {
    for sql in [
        "DELETE FROM members.attempt WHERE expires_at < now() - interval '1 hour'",
        "DELETE FROM members.visit WHERE expires_at < now()",
        "DELETE FROM members.proof_used WHERE expires_at < now()",
        "DELETE FROM members.rate WHERE starts_at < now() - interval '1 day'",
        "DELETE FROM members.token t USING members.session s WHERE s.id = t.session_id
           AND ((t.kind IN ('access', 'over_access') AND t.expires_at < now()) OR s.expires_at < now() OR s.ended_at < now() - interval '7 days')",
        // A code nobody came to collect.
        "DELETE FROM members.session WHERE code_used_at IS NULL AND code_expires_at < now() - interval '1 day'",
    ] {
        sqlx::query(sql).execute(pool).await?;
    }
    Ok(())
}
