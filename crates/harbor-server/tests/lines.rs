//! Every route that changes something leaves a line that says who, what and to whom, in words.
//! A new route takes a step in tests/lines, in the file of its area, or a place in `NO_LINE` with the reason.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;
mod town;
#[path = "lines/access.rs"]
mod walk_access;
#[path = "lines/billing.rs"]
mod walk_billing;
#[path = "lines/content.rs"]
mod walk_content;
#[path = "lines/data.rs"]
mod walk_data;
#[path = "lines/memberships.rs"]
mod walk_memberships;
#[path = "lines/moves.rs"]
mod walk_moves;
#[path = "lines/payments.rs"]
mod walk_payments;
#[path = "lines/people.rs"]
mod walk_people;
#[path = "lines/schedule.rs"]
mod walk_schedule;

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::Request;
use common::{Browser, Reply, app};
use harbor::app::{App, router};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// Routes that take a POST and leave no line, and why.
const NO_LINE: &[(&str, &str)] = &[
    ("beginSignIn", "it only opens the sign-in page, and what comes of it is written when someone comes back"),
    ("lockSession", "it covers a screen and takes nothing away"),
    ("previewMembership", "it saves nothing"),
    ("previewMembershipChange", "it saves nothing"),
    ("previewSplit", "it saves nothing"),
    ("tryMapping", "it saves nothing"),
    ("whoComesAlong", "it only shows who would come along"),
    ("checkContent", "it saves nothing"),
    ("previewContent", "it saves nothing"),
    ("addImage", "it only asks where to send the file, and finishImage writes the line once it is here"),
    ("checkImport", "it reads files that are not moved in yet"),
    ("testProviderAccount", "it only asks the provider whether the account answers"),
    ("readMethodLink", "it only shows the page of a link"),
    ("backFromMethodLink", "it asks how a payment went, and what came of it is written once the provider has said so"),
];

/// Routes that only a team on a shared server has. tests/teams.rs reads their lines.
const OF_A_TEAM: &[&str] = &["allowHelp", "endHelp"];

pub struct Walk {
    pub app: App,
    pub admin: Browser,
    /// Each operation that changes something: its method, its path, and whether it asks for a version.
    routes: Routes,
    walked: Vec<String>,
    wrong: Vec<String>,
}

impl Walk {
    async fn new(pool: PgPool) -> Self {
        let app = app(pool);
        let admin = Browser::staff(&app, "administrator@example.com", &[]).await;
        let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
        let mut routes = BTreeMap::new();
        for (path, methods) in spec["paths"].as_object().unwrap() {
            for (method, r) in methods.as_object().unwrap().iter().filter(|(m, _)| *m != "get") {
                let versioned = r["parameters"].as_array().is_some_and(|p| p.iter().any(|p| p["name"] == "If-Match")) || r["responses"]["412"].is_object();
                routes.insert(r["operationId"].as_str().unwrap().to_string(), (method.to_uppercase(), path.clone(), versioned));
            }
        }
        Self { app, admin, routes, walked: vec![], wrong: vec![] }
    }

    /// Does one thing as the administrator and looks for its line. What is wrong is kept, so that one walk finds all of it.
    pub async fn does(&mut self, operation: &str, ids: &[&str], body: Value) -> Value {
        let last = self.last().await;
        let reply = send(&self.routes, &self.admin, operation, ids, body).await;
        self.done(operation, last, reply).await
    }

    /// The same as somebody else.
    pub async fn does_as(&mut self, who: &Browser, operation: &str, ids: &[&str], body: Value) -> Value {
        let last = self.last().await;
        let reply = send(&self.routes, who, operation, ids, body).await;
        self.done(operation, last, reply).await
    }

    async fn done(&mut self, operation: &str, last: Uuid, reply: Reply) -> Value {
        self.walked.push(operation.into());
        if !reply.status.is_success() {
            self.wrong.push(format!("{operation} was not done: {} {}", reply.status, reply.body));
            return Value::Null;
        }
        self.look(operation, last).await;
        reply.body
    }

    /// Sends a file as it is, which no form does.
    pub async fn sends(&mut self, operation: &str, method: &str, path: &str, kind: &str, file: Vec<u8>) {
        let last = self.last().await;
        let cookie = format!("harbor={}", self.admin.token());
        let ask = Request::builder()
            .method(method)
            .uri(path)
            .header("cookie", cookie)
            .header("x-harbor-request", "1")
            .header("content-type", kind)
            .body(Body::from(file));
        let status = router(self.app.clone()).oneshot(ask.unwrap()).await.unwrap().status();
        self.done(operation, last, Reply { status, headers: Default::default(), body: Value::Null, bytes: vec![] }).await;
    }

    pub async fn last(&self) -> Uuid {
        sqlx::query_scalar("SELECT coalesce((SELECT id FROM platform.audit_log ORDER BY id DESC LIMIT 1), $1)")
            .bind(Uuid::nil())
            .fetch_one(&self.app.pool)
            .await
            .unwrap()
    }

    /// Reads what was written since, the way a person reads it.
    pub async fn look(&mut self, operation: &str, last: Uuid) {
        let lines: Vec<(Uuid, String, Option<Uuid>, bool)> =
            sqlx::query_as("SELECT id, action, part_of, stands_for IS NOT NULL FROM platform.audit_log WHERE id > $1 ORDER BY id")
                .bind(last)
                .fetch_all(&self.app.pool)
                .await
                .unwrap();
        if lines.is_empty() || lines.iter().any(|l| l.1 == "change.unrecorded") {
            self.wrong.push(format!("{operation} left no line"));
        }
        for (id, action, part, head) in lines {
            let of = part.filter(|_| !head).map(|p| format!("&part_of={p}")).unwrap_or_default();
            let page = self.admin.get(&format!("/v1/audit-log?limit=200{of}")).await.body;
            let Some(line) = page["entries"].as_array().into_iter().flatten().find(|e| e["id"] == json!(id)) else {
                self.wrong.push(format!("{operation}: the line {action} is not on the list"));
                continue;
            };
            let said = format!("{} {}", line["title"], line["details"]);
            if said.contains("something") || said.contains("erased") || said.contains('{') {
                self.wrong.push(format!("{operation}: {action} does not say what it is about: {said} from {} {}", line["before"], line["after"]));
            }
            if line["by"].as_str().is_none_or(str::is_empty) {
                self.wrong.push(format!("{operation}: {action} does not say who did it"));
            }
        }
    }

    pub async fn sql(&self, sql: &str) -> String {
        let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_optional(&self.app.pool)
            .await
            .unwrap_or_else(|e| panic!("the database refused a question of this test: {e}"));
        found.unwrap_or_else(|| Uuid::nil().to_string())
    }
}

type Routes = BTreeMap<String, (String, String, bool)>;

async fn send(routes: &Routes, who: &Browser, operation: &str, ids: &[&str], body: Value) -> Reply {
    let (method, path, versioned) = routes.get(operation).unwrap_or_else(|| panic!("no route is called {operation}"));
    let mut parts = path.split(['{', '}']);
    let mut at = parts.next().unwrap().to_string();
    let mut ids = ids.iter();
    while let Some(name) = parts.next() {
        at += ids.next().unwrap_or_else(|| panic!("{operation} needs {name}"));
        at += parts.next().unwrap();
    }
    if !versioned {
        return who.send(method, &at, None, Some(body)).await;
    }
    // The versions are tried from the first on, which spares each step from reading it.
    for version in 1..30 {
        let reply = who.send(method, &at, Some(version), Some(body.clone())).await;
        if reply.status != 412 {
            return reply;
        }
    }
    panic!("{operation} has no version below 30");
}

/// An id in an answer, or one that nothing has when the step before did not work.
pub fn id(v: &Value) -> String {
    v["id"].as_str().map_or(Uuid::nil().to_string(), Into::into)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_change_leaves_a_line(pool: PgPool) {
    let mut w = Walk::new(pool.clone()).await;
    let club = common::club::open(pool.clone()).await;
    walk_people::walk(&mut w).await;
    walk_memberships::walk(&mut w, &club).await;
    walk_schedule::walk(&mut w).await;
    walk_billing::walk(&mut w).await;
    walk_content::walk(&mut w).await;
    walk_data::walk(&mut w).await;
    walk_moves::walk(&mut w).await;
    walk_access::walk(&mut w).await;

    for operation in NO_LINE.iter().map(|n| &n.0).chain(OF_A_TEAM) {
        assert!(w.routes.contains_key(*operation), "{operation} is no route any more");
    }
    for operation in w.routes.keys() {
        let elsewhere = walk_payments::STEPS.iter().chain(OF_A_TEAM).any(|o| o == operation);
        if !elsewhere && !w.walked.contains(operation) && !NO_LINE.iter().any(|n| n.0 == operation) {
            w.wrong.push(format!("{operation} has no step in tests/lines, so nothing shows that it leaves a line"));
        }
    }
    assert!(w.wrong.is_empty(), "\n{}\n", w.wrong.join("\n"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payments_leave_a_line_wherever_they_are_taken(pool: PgPool) {
    let mut w = Walk::new(pool).await;
    walk_payments::walk(&mut w).await;
    for operation in walk_payments::STEPS {
        assert!(w.walked.iter().any(|o| o == operation), "{operation} was not walked");
    }
    assert!(w.wrong.is_empty(), "\n{}\n", w.wrong.join("\n"));
}
