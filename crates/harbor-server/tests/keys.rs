//! A request that is repeated after a timeout does nothing twice, and a secret in its answer is not kept.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::BTreeSet;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, world};
use common::{Client, app, with_key, with_person};
use harbor::change::NEEDS_KEY;
use serde_json::{Value, json};
use sqlx::PgPool;

/// Changes that move no money and change nothing that is owed, or that cannot happen twice by themselves.
const FREE: &[&str] = &[
    // Repeated, these find what the first one made or did.
    "POST /v1/billing/accounts",
    "POST /v1/billing/accounts/{id}/methods",
    "POST /v1/billing/debts/{id}/promise",
    "POST /v1/billing/methods/{id}",
    "POST /v1/billing/runs",
    "POST /v1/billing/runs/{id}/comparisons",
    "POST /v1/billing/setups/{id}/pretend",
    "POST /v1/payments/{id}/pretend",
    "POST /v1/payments/{id}/ask",
    "POST /v1/payments/{id}/found",
    "POST /v1/payments/{id}/keep-credit",
    "POST /v1/payments/{id}/let-go",
    "POST /v1/payments/{id}/looked",
    "POST /v1/price-increases",
    // A desk has one open drawer.
    "POST /v1/desk/drawers",
    // A machine names each entry itself, and each code works once.
    "POST /v1/machine/entries",
    "POST /v1/machine/pair",
    "POST /v1/sign",
    "POST /v1/sign/code",
    "POST /v1/sign/code/check",
    // A person can be booked or enrolled once, and a booking cancelled once.
    "POST /v1/appointments",
    "POST /v1/bookings",
    "POST /v1/bookings/{id}/cancel",
    "POST /v1/bookings/{id}/promote",
    "POST /v1/bookings/{id}/spot",
    "POST /v1/enrolments/{id}/cancel",
    "POST /v1/programs/{id}/enrolments",
    "POST /v1/schedule/sessions/{id}/attendance",
    // The version stands in If-Match, and a request ends once.
    "PUT /v1/clubs/{id}/front",
    "POST /v1/clubs/{id}/front/compared/{request}/look",
    "POST /v1/requests/{id}/settle",
    "POST /v1/requests/{id}/told",
    "POST /v1/me/bookings",
    "DELETE /v1/me/bookings/{id}",
    // Each code and each refresh token works once.
    "POST /v1/oauth/token",
    // Moving a club. These find what the first one made or did, or write the same again, and none of them charges.
    "POST /v1/moves",
    "PUT /v1/moves/{id}",
    "PUT /v1/moves/{id}/asks/{kind}",
    "PUT /v1/moves/{id}/changes/{change}",
    "POST /v1/moves/{id}/close",
    "PUT /v1/moves/{id}/days/{day}",
    "POST /v1/moves/{id}/drop",
    "PUT /v1/moves/{id}/freeze",
    "DELETE /v1/moves/{id}/gates/{gate}/pass",
    "PUT /v1/moves/{id}/gates/{gate}/pass",
    "POST /v1/moves/{id}/incoming/{change}/settle",
    "POST /v1/moves/{id}/parts/{part}/waive",
    "POST /v1/moves/{id}/people",
    "POST /v1/moves/{id}/proofs",
    "POST /v1/moves/{id}/reasons",
    "POST /v1/moves/{id}/sample",
    "PUT /v1/moves/{id}/sample/{person}",
    "POST /v1/moves/{id}/sheet",
    "PUT /v1/moves/{id}/sheet/{line}",
    "PUT /v1/moves/{id}/staff",
    "POST /v1/moves/{id}/turns/{turn}/stop",
    "PUT /v1/moves/{id}/turns/{turn}/last-charges",
    "PUT /v1/moves/{id}/turns/{turn}/unbilled",
    "POST /v1/moves/{id}/who-pays",
    "PUT /v1/feeds/{source}",
    "POST /v1/feeds/{source}/key",
    "PUT /v1/connections/address",
    "DELETE /v1/feeds/{source}/connection",
    "POST /v1/feeds/{source}/connection",
    "PUT /v1/feeds/{source}/connection",
    "POST /v1/imports/{id}/never-billed",
    "DELETE /v1/feeds/{source}/app",
    "POST /v1/feeds/{source}/app",
    "PUT /v1/feeds/{source}/app",
    // A club that is connected stays so, and is not connected twice.
    "PUT /v1/feeds/{source}/clubs",
    "POST /v1/feeds/{source}/connect",
    "POST /v1/imports/{id}/nobody-shares",
    // Looking at stored ways to pay and asking for new ones. The provider is asked, and nobody is charged.
    "POST /v1/billing/provider-accounts/{id}/test",
    "POST /v1/clubs/{id}/method-links",
    "POST /v1/clubs/{id}/moving/exceptions",
    "POST /v1/clubs/{id}/moving/stored-file",
    "POST /v1/clubs/{id}/proving",
    "POST /v1/clubs/{id}/proving/fix",
    "POST /v1/clubs/{id}/terminals",
    "POST /v1/method-links/back",
    "POST /v1/method-links/open",
    // The second one takes the place of the first, and only the provider's answer moves money.
    "POST /v1/billing/accounts/{id}/pay-link",
    "POST /v1/method-links/read",
    "DELETE /v1/switch-exceptions/{id}",
    "DELETE /v1/terminals/{id}",
    // Nothing is written.
    "POST /v1/machine/check",
    "POST /v1/machine/report",
    "POST /v1/message-kinds/{kind}/preview",
    "POST /v1/me/memberships/quote",
    "POST /v1/me/memberships/{id}/changes/preview",
    "POST /v1/billing/by-itself/look",
    "POST /v1/billing/splits/preview",
    "POST /v1/content/{id}/check",
    "POST /v1/content/{id}/preview",
    "POST /v1/imports/{id}/mapping/try",
    "POST /v1/memberships/preview",
    "POST /v1/memberships/{id}/changes/preview",
    // Publishing changes what the next member is offered. Nobody who has joined owes anything else.
    "POST /v1/content",
    "POST /v1/content/images",
    "PATCH /v1/content/images/{id}",
    "POST /v1/content/images/{id}/finish",
    "POST /v1/content/releases",
    "PATCH /v1/content/releases/{id}",
    "POST /v1/content/releases/{id}/publish",
    "POST /v1/content/differences/{version_id}/seen",
    "POST /v1/content/{id}/answer",
    "POST /v1/content/{id}/ask",
    "POST /v1/content/{id}/call-off",
    "DELETE /v1/content/{id}/draft",
    "PATCH /v1/content/{id}/draft",
    "POST /v1/content/{id}/draft",
    "POST /v1/content/{id}/publish",
    "POST /v1/prices-for-new-members/publish",
    "POST /v1/content/{id}/restore",
    // No money.
    "DELETE /v1/apps/{id}",
    "DELETE /v1/help",
    "DELETE /v1/me/sessions/{id}",
    "POST /v1/me/entry-cards",
    "DELETE /v1/people/{id}/sign-ins",
    "PATCH /v1/me",
    "POST /v1/apps",
    "POST /v1/clubs",
    "PATCH /v1/clubs/{id}",
    "POST /v1/club-sets",
    "PUT /v1/club-sets/{id}",
    "DELETE /v1/club-sets/{id}",
    "POST /v1/regions",
    "PUT /v1/regions/{id}",
    "DELETE /v1/regions/{id}",
    "POST /v1/regions/{id}/look",
    "POST /v1/help",
    "POST /v1/me/sign-links",
    "POST /v1/oauth/revoke",
    "PUT /v1/apps/{id}",
    "PUT /v1/apps/{id}/proof",
    "POST /v1/apps/{id}/secret",
    "PUT /v1/apps/{id}/own-sign-in",
    "DELETE /v1/apps/{id}/own-sign-in",
    "PUT /v1/member-sign-in",
    "POST /v1/member-sign-in/providers",
    "DELETE /v1/member-sign-in/providers/{id}",
    "POST /v1/email-changes/{id}/settle",
    "POST /v1/me/identity",
    "PUT /v1/people/{id}/adult",
    "POST /v1/activities",
    "PUT /v1/activities/{id}",
    "PUT /v1/activities/{id}/club",
    "POST /v1/activity-groups",
    "PUT /v1/activity-groups/{id}",
    "POST /v1/blocks/{id}/lift",
    "POST /v1/booking-rules",
    "PUT /v1/booking-rules/{id}",
    "POST /v1/companies",
    "PATCH /v1/companies/{id}",
    "POST /v1/companies/{id}/agreements",
    "POST /v1/companies/{id}/contacts",
    "POST /v1/companies/{id}/people",
    "PATCH /v1/company-contacts/{id}",
    "POST /v1/company-contacts/{id}/end",
    "POST /v1/cover/{id}/take",
    "POST /v1/cover/{id}/withdraw",
    "POST /v1/exports",
    // The mark of a look is used once, so a repeat does nothing.
    "POST /v1/bulk/{action}",
    "DELETE /v1/jobs/{id}",
    "POST /v1/list-exports",
    "POST /v1/views",
    "PATCH /v1/views/{id}",
    "DELETE /v1/views/{id}",
    "PUT /v1/games/{id}/score",
    "PATCH /v1/household-people/{id}",
    "POST /v1/household-people/{id}/leave",
    "POST /v1/households",
    "PATCH /v1/households/{id}",
    "POST /v1/households/{id}/people",
    "POST /v1/imports",
    "POST /v1/imports/{id}/check",
    "POST /v1/imports/{id}/arrivals",
    "POST /v1/imports/{id}/load",
    "PUT /v1/imports/{id}/mapping",
    "POST /v1/instructor-away/{id}/end",
    "POST /v1/instructor-qualifications/{id}/end",
    "POST /v1/instructors",
    "PUT /v1/instructors/{id}",
    "POST /v1/instructors/{id}/away",
    "PUT /v1/instructors/{id}/hours",
    "PUT /v1/instructors/{id}/members",
    "PUT /v1/instructors/{id}/photo",
    "POST /v1/instructors/{id}/qualifications",
    "POST /v1/instructors/{id}/rates",
    "POST /v1/keys",
    "DELETE /v1/keys/{id}",
    "POST /v1/levels",
    "POST /v1/people",
    "PATCH /v1/people/{id}",
    "POST /v1/people/{id}/blocks",
    "POST /v1/people/{id}/notes",
    "POST /v1/prices-for-new-members/publish",
    "POST /v1/programs",
    "PUT /v1/programs/{id}",
    "POST /v1/programs/{id}/games",
    "POST /v1/programs/{id}/levels",
    "POST /v1/programs/{id}/parts",
    "POST /v1/programs/{id}/teams",
    "POST /v1/qualifications",
    "POST /v1/relationships",
    "PATCH /v1/relationships/{id}",
    "POST /v1/relationships/{id}/end",
    "POST /v1/rental-agreements",
    "POST /v1/rental-agreements/preview",
    "POST /v1/rental-agreements/{id}/cancel",
    "POST /v1/rental-agreements/{id}/confirm",
    "POST /v1/rental-agreements/{id}/contact",
    "POST /v1/rental-agreements/{id}/dates/{date}/cancel",
    "POST /v1/rental-agreements/{id}/dates/{date}/move",
    "POST /v1/rental-agreements/{id}/hold",
    "POST /v1/rentals",
    "POST /v1/rentals/{id}/answer",
    "POST /v1/roles",
    "DELETE /v1/roles/{id}",
    "PUT /v1/roles/{id}",
    "PUT /v1/roles/{id}/directory",
    "POST /v1/schedule/holds",
    "POST /v1/schedule/holds/{id}/remove",
    "POST /v1/schedule/patterns",
    "PATCH /v1/schedule/patterns/{id}",
    "POST /v1/schedule/patterns/{id}/end",
    "POST /v1/schedule/publish",
    "POST /v1/schedule/sessions",
    "PATCH /v1/schedule/sessions/{id}",
    "POST /v1/schedule/sessions/{id}/cancel",
    "POST /v1/schedule/sessions/{id}/cover",
    "POST /v1/schedule/uncovered",
    "POST /v1/seasons",
    "PUT /v1/seasons/{id}",
    "POST /v1/seasons/{id}/roll",
    "DELETE /v1/session",
    "POST /v1/session",
    "POST /v1/session/begin",
    "POST /v1/session/lock",
    "DELETE /v1/session/open/{id}",
    "POST /v1/session/passkeys",
    "POST /v1/session/passkeys/ask",
    "POST /v1/session/passkeys/prove",
    "DELETE /v1/session/passkeys/{id}",
    "POST /v1/session/return",
    "POST /v1/setup/look",
    "PUT /v1/setup/steps/{step}",
    "POST /v1/sign-in/emergency/read",
    "POST /v1/sign-in/providers",
    "DELETE /v1/sign-in/providers/{id}",
    "PATCH /v1/sign-in/providers/{id}",
    "POST /v1/sign-in/providers/{id}/groups",
    "DELETE /v1/sign-in/providers/{id}/groups/{rule}",
    "POST /v1/sign-in/providers/{id}/invitations",
    "POST /v1/sign-in/providers/{id}/off",
    "POST /v1/sign-in/providers/{id}/on",
    "PUT /v1/sign-in/rule",
    "PUT /v1/sign-in/settings",
    "POST /v1/spaces",
    "PUT /v1/spaces/{id}",
    "PUT /v1/spaces/{id}/parts",
    "POST /v1/staff",
    "PATCH /v1/staff/{id}",
    "DELETE /v1/staff/{id}/passkeys/{passkey}",
    "POST /v1/staff/{id}/passkeys/{passkey}/allow",
    "POST /v1/staff/{id}/second-step",
    "DELETE /v1/staff/{id}/sessions",
    "POST /v1/team-members/{id}/answer",
    "POST /v1/teams/{id}/invites",
    "POST /v1/updates",
    "POST /v1/access/machines",
    "POST /v1/access/machines/{id}/code",
    "POST /v1/access/machines/{id}/switch-off",
    "PUT /v1/access/plans/{id}",
    "POST /v1/access/points",
    "POST /v1/access/points/{id}/close",
    "PUT /v1/access/rules",
    "PUT /v1/access/screens",
    "POST /v1/access/screens/follow",
    "PUT /v1/members/look",
    "POST /v1/members/look/follow",
    "POST /v1/attachments/{id}/remove",
    "POST /v1/desk/entries",
    "POST /v1/desk/entries/{id}/undo",
    "POST /v1/desk/gift-cards/look",
    "POST /v1/desk/guests",
    "POST /v1/desk/guests/{id}/cancel",
    "POST /v1/desk/loans",
    "POST /v1/desk/loans/{id}/return",
    "POST /v1/desk/notes/{id}/done",
    "PUT /v1/desk/pay-methods",
    "POST /v1/desk/scan",
    "POST /v1/desk/screen/scan",
    "POST /v1/desk/waiting/leave",
    "POST /v1/desk/waiting/take",
    "PUT /v1/document-keeping",
    "POST /v1/document-requirements",
    "POST /v1/document-requirements/{id}/end",
    "PUT /v1/document-rules",
    "POST /v1/document-templates",
    "PUT /v1/document-templates/{id}/draft",
    "POST /v1/document-templates/{id}/publish",
    "POST /v1/document-templates/{id}/retire",
    "PUT /v1/document-approval",
    "POST /v1/document-templates/{id}/answer",
    "POST /v1/document-templates/{id}/ask",
    "POST /v1/document-templates/{id}/call-off",
    "POST /v1/documents/signed-before",
    "POST /v1/documents/{id}/take-back",
    "POST /v1/letter-rules",
    "POST /v1/letter-rules/{id}/end",
    "POST /v1/message-adapters",
    "PUT /v1/message-adapters/{id}",
    "POST /v1/message-adapters/{id}/check",
    "PUT /v1/message-adapters/{id}/links",
    "POST /v1/message-adapters/{id}/word",
    "POST /v1/message-kinds",
    "PUT /v1/message-kinds/{kind}",
    "POST /v1/message-kinds/{kind}/back",
    "POST /v1/message-kinds/{kind}/call-off",
    "PUT /v1/message-kinds/{kind}/draft",
    "POST /v1/message-kinds/{kind}/end",
    "POST /v1/message-kinds/{kind}/publish",
    "POST /v1/message-kinds/{kind}/test",
    "PUT /v1/message-rules",
    "POST /v1/message-rules/waiting-prices",
    "PUT /v1/message-setup",
    "POST /v1/message-stops/{id}/lift",
    "POST /v1/people/{id}/attachments",
    "POST /v1/people/{id}/cards",
    "POST /v1/people/{id}/cards/end",
    "POST /v1/people/{id}/consents",
    "POST /v1/people/{id}/export",
    "POST /v1/people/{id}/hold",
    "POST /v1/people/{id}/hold/end",
    "PUT /v1/people/{id}/language",
    "PUT /v1/session/language",
    "POST /v1/people/{id}/papers/forget",
    "POST /v1/people/{id}/papers/forget/agree",
    "POST /v1/people/{id}/papers/forget/stop",
    "PUT /v1/people/{id}/photo",
    "PUT /v1/people/{id}/photo/choice",
    "POST /v1/people/{id}/sign-links",
    "PUT /v1/relationships/{id}/proof",
    "POST /v1/sign/electronic",
    "POST /v1/stock",
    "PUT /v1/stock/{id}",
    "POST /v1/stock/{id}/movements",
    "POST /v1/stock/{id}/retire",
    "POST /v1/unsubscribe/{code}",
    "POST /v1/webhook-deliveries/{id}/resend",
    "POST /v1/webhooks",
    "PUT /v1/webhooks/{id}",
    "POST /v1/webhooks/{id}/secret",
    "POST /v1/webhooks/{id}/test",
];

/// Names that sound like a secret and are none: codes a club gives its own accounts and taxes, the reason something cannot be published, and addresses that need signing in.
const NO_SECRET: &[(&str, &str)] = &[
    // Where a club sends things, which staff who may change it can read again, and where a button leads.
    ("Adapter", "url"),
    ("Endpoint", "url"),
    ("MessageBlock", "link"),
    // A color.
    ("MembersShade", "link"),
    ("PayMethod", "code"),
    // Whether a code has to be typed in, and what there is to do for somebody.
    ("SignPage", "asks_code"),
    ("SigningRule", "asks_code"),
    ("Todo", "code"),
    ("ContentFound", "code"),
    ("Export", "url"),
    // Where a member pays. A repeat gets the same page again, so nobody pays on two.
    ("JoinedPlan", "pay_url"),
    ("Page", "url"),
    // The answer with the codes for a door is never kept.
    ("EntryCard", "code"),
    // An address of Harbor's own that only answers the member who is signed in.
    ("MyRequest", "url"),
    // The answer with a member's tokens is never kept.
    ("Tokens", "access_token"),
    ("Tokens", "refresh_token"),
    // Neither is the answer with a new secret for an app.
    ("AppSecret", "secret"),
    // Whether there is one, and whether passwords are used.
    ("AppProof", "has_secret"),
    ("MemberSignInSettings", "old_password"),
    ("MemberSignInSettings", "password"),
    ("HomeAddress", "postal_code"),
    ("LedgerAccount", "code"),
    ("LedgerAccount", "export_code"),
    ("PlanAccounting", "ledger_code"),
    ("ProviderField", "code"),
    ("ProviderKind", "code"),
    ("Settings", "default_ledger_code"),
    ("Settings", "fee_ledger_code"),
    ("SetupStep", "code"),
    ("TaxCategory", "code"),
    ("Trip", "url"),
];

/// An id that nothing has.
const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

/// Files that open without a fresh sign in, and why. Any other file is for a person who signed in within the last ten minutes.
const NO_PROOF: &[(&str, &str)] = &[
    ("/v1/billing/journal.csv", "sums of the books, about nobody"),
    ("/v1/imports/template", "blank files"),
    ("/v1/imports/{id}/problems.csv", "lines of files that whoever reads this sent"),
    ("/v1/jobs/{id}/file", "asks when the list in it is about people, which tests/list_files.rs tries"),
    ("/v1/moves/example.zip", "invented people"),
    ("/v1/moves/{id}/plan.csv", "steps and days"),
    ("/v1/moves/{id}/sheet.csv", "steps, times and who does them"),
];

/// A key that may take a copy of everything fetches this one.
const FOR_A_KEY: &str = "/v1/exports/{id}/file";

fn changes(spec: &Value) -> Vec<(String, String, &Value)> {
    let paths = spec["paths"].as_object().unwrap().iter();
    let all = paths.flat_map(|(path, methods)| methods.as_object().unwrap().iter().map(move |(method, what)| (method.to_uppercase(), path.clone(), what)));
    all.filter(|(method, ..)| method != "GET").collect()
}

#[test]
fn every_change_says_whether_it_needs_a_key() {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let all: BTreeSet<String> = changes(&spec).into_iter().map(|(method, path, _)| format!("{method} {path}")).collect();
    let keyed: BTreeSet<String> = NEEDS_KEY.iter().map(|(method, path)| format!("{method} {path}")).collect();
    let free: BTreeSet<String> = FREE.iter().map(|f| f.to_string()).collect();
    assert_eq!(keyed.intersection(&free).collect::<Vec<_>>(), Vec::<&String>::new(), "in both lists");
    let said: BTreeSet<String> = keyed.union(&free).cloned().collect();
    assert_eq!(all.difference(&said).collect::<Vec<_>>(), Vec::<&String>::new(), "if it moves money or changes what is owed, add it to NEEDS_KEY");
    assert_eq!(said.difference(&all).collect::<Vec<_>>(), Vec::<&String>::new(), "there is no such route any more");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_needs_a_fresh_sign_in_or_a_reason(pool: PgPool) {
    let app = app(pool);
    let (person, program) = (with_person(&app, harbor::auth::PERMISSIONS).await, with_key(&app, harbor::auth::PERMISSIONS).await);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&app.pool).await.unwrap();
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let is_file = |what: &Value| {
        what["responses"].as_object().unwrap().values().any(|r| ["text/csv", "application/zip"].iter().any(|kind| r["content"].get(kind).is_some()))
    };
    let mut open = BTreeSet::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for method in methods.as_object().unwrap().iter().filter(|(_, what)| is_file(what)).map(|(method, _)| method.to_uppercase()) {
            let part = |p: &str| if p.starts_with('{') { NOBODY.to_string() } else { p.to_string() };
            let to = path.split('/').map(part).collect::<Vec<_>>().join("/") + &format!("?club_id={NOBODY}&from=2030-01-07&to=2030-01-07");
            let old = person.send(&method, &to, None).await;
            if old.body["type"] != "prove_again" {
                open.insert(path.as_str());
            } else if path != FOR_A_KEY {
                assert_eq!(program.send(&method, &to, None).await.status, StatusCode::FORBIDDEN, "{method} {path} for a key");
            }
        }
    }
    let said: BTreeSet<&str> = NO_PROOF.iter().map(|(path, _)| *path).collect();
    assert_eq!(open.difference(&said).collect::<Vec<_>>(), Vec::<&&str>::new(), "ask with proved_person(), or say in NO_PROOF why not");
    assert_eq!(said.difference(&open).collect::<Vec<_>>(), Vec::<&&str>::new(), "these ask by now, or are gone");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_a_key_no_money_moves(pool: PgPool) {
    let app = app(pool);
    let desk = with_person(&app, harbor::auth::PERMISSIONS).await;
    // Those of members are tried in developers.rs, with a member.
    for (method, path) in NEEDS_KEY.iter().filter(|r| !r.1.starts_with("/v1/me/")) {
        let part = |p: &str| if p.starts_with('{') { "0190a000-0000-7000-8000-000000000000".to_string() } else { p.to_string() };
        let path = path.split('/').map(part).collect::<Vec<_>>().join("/");
        let desk = || Client { app: app.clone(), headers: desk.headers.clone() };
        for sent in [desk(), desk().with("idempotency-key", "")] {
            let r = sent.send(method, &path, Some(json!({}))).await;
            assert_eq!((r.status, r.body["type"].as_str()), (StatusCode::BAD_REQUEST, Some("key_needed")), "{method} {path}: {}", r.body);
        }
        let r = desk().with("idempotency-key", "one").send(method, &path, Some(json!({}))).await;
        assert_ne!(r.body["type"], "key_needed", "{method} {path}");
    }
}

/// The desk with one key, as a program that repeats a request has it.
async fn again(w: &World, key: &str) -> Client {
    with_person(&w.app, EVERYTHING).await.with("idempotency-key", key)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_that_is_sent_twice_is_taken_once(pool: PgPool) {
    let w = world(app(pool), &[""]).await;
    w.billed().await;
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "cash" });
    let desk = again(&w, "till 1").await;
    let (one, two) = (desk.send("POST", "/v1/payments", Some(cash.clone())).await, desk.send("POST", "/v1/payments", Some(cash)).await);
    assert_eq!((one.status, two.status), (StatusCode::CREATED, StatusCode::CREATED), "{} {}", one.body, two.body);
    assert_eq!(one.body["id"], two.body["id"]);
    assert_eq!(w.owes(0).await, 12_900 - 5_000);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_gift_card_code_is_given_once_and_not_kept(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let card = json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "cash" });
    let desk = again(&w, "card 1").await;
    let (one, two) = (desk.send("POST", "/v1/billing/gift-cards", Some(card.clone())).await, desk.send("POST", "/v1/billing/gift-cards", Some(card)).await);
    assert_eq!((one.status, two.status), (StatusCode::CREATED, StatusCode::CREATED), "{} {}", one.body, two.body);
    let code = one.body["code"].as_str().unwrap();
    assert_eq!((&two.body["id"], &two.body["code"], &two.body["shown_once"]), (&one.body["id"], &Value::Null, &json!(true)));
    assert_eq!(one.body["shown_once"], Value::Null);
    let kept: Vec<String> = sqlx::query_scalar("SELECT response::text FROM platform.request_key WHERE response IS NOT NULL").fetch_all(&w.pool).await.unwrap();
    assert!(!kept.is_empty() && kept.iter().all(|k| !k.contains(code)), "the code is in the database");
}

/// Every type an answer is made of, starting from one part of the description.
fn types<'a>(spec: &'a Value, from: &'a Value, found: &mut BTreeSet<&'a str>) {
    match from {
        Value::Object(o) => {
            if let Some(name) = o.get("$ref").and_then(Value::as_str).and_then(|r| r.rsplit('/').next())
                && found.insert(name)
            {
                types(spec, &spec["components"]["schemas"][name], found);
            }
            o.values().for_each(|v| types(spec, v, found));
        }
        Value::Array(all) => all.iter().for_each(|v| types(spec, v, found)),
        _ => {}
    }
}

/// The names of the fields a type has, also when it is put together from others.
fn fields<'a>(of: &'a Value, out: &mut Vec<(&'a str, &'a Value)>) {
    out.extend(of["properties"].as_object().into_iter().flatten().map(|(name, what)| (name.as_str(), what)));
    for part in ["allOf", "oneOf"].iter().filter_map(|p| of[*p].as_array()).flatten() {
        fields(part, out);
    }
}

#[test]
fn a_secret_in_an_answer_is_marked() {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut found = BTreeSet::new();
    for (_, _, what) in changes(&spec) {
        types(&spec, &what["responses"], &mut found);
    }
    let mut open = Vec::new();
    let mut marked = Vec::new();
    for name in found {
        let mut all = Vec::new();
        fields(&spec["components"]["schemas"][name], &mut all);
        for (field, what) in all {
            let sounds = ["code", "secret", "token", "link", "url", "password"].iter().any(|s| field == *s || field.ends_with(&format!("_{s}")));
            if what.to_string().contains("\"#/components/schemas/Secret\"") {
                marked.push(format!("{name}.{field}"));
            } else if sounds && !NO_SECRET.contains(&(name, field)) {
                open.push(format!("{name}.{field}"));
            }
        }
    }
    assert_eq!(open, Vec::<String>::new(), "make it a change::Secret, so it is not kept with the answer");
    let shown_once = [
        "ContentSending.url",
        "DeliveryKey.key",
        "GiftCard.code",
        "LinkPage.url",
        "MadeAdapter.secret",
        "MadeKey.key",
        "MethodLinkMade.url",
        "PairCode.code",
        "PayLinkMade.url",
        "SendTo.url",
        "SigningLink.url",
        "StoreSetup.url",
        "WithSecret.secret",
    ];
    assert_eq!(marked, shown_once);
}
