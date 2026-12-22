use std::sync::Arc;

use harbor::app::Work;
use harbor::signin::{Install, PasswordPage};
use serde_json::{Value, json};

use super::common::Browser;
use super::common::provider::{CLIENT, Provider, SECRET};
use super::{Walk, id};

const HOME: &str = "https://harbor.example.com";

pub async fn walk(w: &mut Walk) {
    let desk = role(w, "Front desk").await;
    let manager = role(w, "Club manager").await;
    let club = w.sql("SELECT id::text FROM platform.club LIMIT 1").await;

    let trainer = |permissions: &[&str]| json!({ "name": "Trainer", "about": "", "permissions": permissions });
    let made = id(&w.does("addRole", &[], trainer(&["schedule.read"])).await);
    w.does("changeRole", &[&made], trainer(&["schedule.read", "people.read"])).await;
    w.does("removeRole", &[&made], json!({})).await;
    let key = w.does("makeKey", &[], json!({ "name": "Website", "permissions": ["content.read"] })).await;
    w.does("revokeKey", &[&id(&key)], json!({})).await;

    let invite = json!({ "name": "Noor Haddad", "email": "noor@example.com", "way": "link", "roles": [{ "role_id": desk, "clubs": null }] });
    let noor = id(&w.does("inviteStaff", &[], invite).await);
    for change in [
        json!({ "roles": [{ "role_id": manager, "clubs": [club] }] }),
        json!({ "roles": [{ "role_id": manager, "clubs": null }] }),
        json!({ "name": "Noor Haddad Reed" }),
        json!({ "off": true }),
        json!({ "off": false }),
    ] {
        w.does("changeStaff", &[&noor], change).await;
    }
    w.does("endStaffSessions", &[&noor], json!({})).await;
    w.does("saveSignInSettings", &[], json!({ "idle_minutes": 15, "session_hours": 8 })).await;

    provider(w, &desk).await;
    second_step(w, &noor).await;
    update(w).await;
    sessions(w).await;
}

async fn role(w: &Walk, name: &str) -> String {
    w.sql(&format!("SELECT id::text FROM platform.role WHERE name = '{name}'")).await
}

async fn provider(w: &mut Walk, desk: &str) {
    let p = Provider::start().await;
    let about = json!({ "kind": "openid", "name": "Tidewater", "issuer": p.issuer, "client_id": CLIENT, "client_secret": SECRET, "address": HOME,
        "domains": ["tidewater.example.com"], "groups_claim": "groups" });
    let made = id(&w.does("addProvider", &[], about).await);
    p.person(json!({ "sub": "u-first", "email": "administrator@tidewater.example.com", "name": "Administrator" }));
    let begun = w.admin.post("/v1/session/begin", json!({ "purpose": "try", "way": made, "address": HOME })).await.body;
    let (state, code) = p.visit(begun["url"].as_str().unwrap());
    w.does("finishSignIn", &[], json!({ "state": state, "code": code })).await;
    w.does("switchProviderOn", &[&made], json!({})).await;
    let with: Value = w.does("addGroupRule", &[&made], json!({ "group_value": "g1", "label": "Desk", "role_id": desk, "clubs": null })).await;
    w.does("removeGroupRule", &[&made, &id(&with["groups"][0])], json!({})).await;
    w.does("changeProvider", &[&made], json!({ "name": "Tidewater staff" })).await;
    w.does("switchProviderOff", &[&made], json!({})).await;
    w.does("removeProvider", &[&made], json!({})).await;
}

async fn second_step(w: &mut Walk, staff: &str) {
    let sql = "INSERT INTO platform.staff_identity (id, staff_user_id, issuer, subject, email) VALUES (gen_random_uuid(), '{}', 'passwords', 'noor', 'noor@example.com') RETURNING id::text";
    w.sql(&sql.replace("{}", staff)).await;
    // Only an installation with password accounts can ask for a new second step.
    let page = PasswordPage { authorize_url: HOME.into(), sign_out_url: HOME.into(), add_passkey_url: HOME.into(), client_id: CLIENT.into() };
    let usual = w.admin.client.app.clone();
    w.admin.client.app.sign_in = Arc::new(Install { password: Some(page), links: true, first_admin: None });
    w.admin.client.app.directory = None;
    w.does("resetSecondStep", &[staff], json!({})).await;
    w.admin.client.app = usual;
}

/// Only an installation on AWS updates itself, so this one says it is there.
async fn update(w: &mut Walk) {
    let status = json!({ "state": "available", "latest": { "version": "99.0.0" } });
    w.app.files.put("updates/status.json", status.to_string().into_bytes()).await.unwrap();
    w.admin.client.app.work = Work::Queue;
    w.does("startUpdate", &[], json!({ "version": "99.0.0" })).await;
    w.admin.client.app.work = Work::Caller;
}

async fn sessions(w: &mut Walk) {
    let elsewhere = Browser::new(&w.app);
    elsewhere.link("administrator@example.com").await;
    let open = w.admin.get("/v1/session/profile").await.body["sessions"].clone();
    let other = open.as_array().unwrap().iter().find(|s| s["here"] == false).unwrap().clone();
    w.does("endSession", &[&id(&other)], json!({})).await;
    let (token, _) = harbor::auth::sign_in_link(&w.app.pool, "administrator@example.com", "Administrator").await.unwrap();
    w.does("signInWithLink", &[], json!({ "token": token })).await;
    let other = Browser::new(&w.app);
    other.link("administrator@example.com").await;
    w.does_as(&other, "signOut", &[], json!({})).await;
}
