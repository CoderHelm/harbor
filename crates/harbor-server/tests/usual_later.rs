//! The member's side of the demo: one invented member in each copy, who reaches nothing of the staff, nobody else's
//! things and no other copy. No install that is not the demo has any of it.
#![allow(clippy::unwrap_used, dead_code, unused_imports)]

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, header};
use common::{Client, Reply, app};
use harbor::address::Address;
use harbor::app::App;
use harbor::demo;
use harbor::hosted::front::{self, Demo};
use harbor::hosted::keeper::keep;
use harbor::hosted::{Limits, Places};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

fn limits() -> Limits {
    Limits { copies: 4, from_one_address: 4, ready: 2, people: 300, ..Limits::default() }
}

/// A browser with its cookies, and the token its page holds while it shows the member.
struct Visitor {
    demo: Arc<Demo>,
    cookies: Vec<(String, String)>,
    token: Option<String>,
}

impl Visitor {
    async fn new(demo: &Arc<Demo>) -> Self {
        let mut it = Self { demo: demo.clone(), cookies: vec![], token: None };
        let reply = it.staff("POST", "/v1/demo", json!({})).await;
        assert_eq!(reply.body["state"], "ready", "{:?}", reply.body);
        it
    }
    async fn ask(&mut self, method: &str, path: &str, body: Option<Value>, token: Option<&str>) -> Reply {
        let mut r = Request::builder().method(method).uri(path).header("x-harbor-request", "1").header("content-type", "application/json");
        if !self.cookies.is_empty() {
            r = r.header(header::COOKIE, self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; "));
        }
        if path == "/v1/invoices" {
            r = r.header("idempotency-key", Uuid::now_v7().to_string());
        }
        if let Some(token) = token {
            r = r.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let mut r = r.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        r.extensions_mut().insert(Address("192.0.2.1".into()));
        let (parts, body) = front::router(self.demo.clone()).oneshot(r).await.unwrap().into_parts();
        for cookie in parts.headers.get_all(header::SET_COOKIE) {
            let (name, value) = cookie.to_str().unwrap().split(';').next().unwrap().split_once('=').unwrap();
            self.cookies.retain(|c| c.0 != name);
            self.cookies.push((name.into(), value.into()));
        }
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        Reply { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes }
    }
    async fn staff(&mut self, method: &str, path: &str, body: Value) -> Reply {
        let body = (method != "GET").then_some(body);
        self.ask(method, path, body, None).await
    }
    /// Turns to the member's side.
    async fn member(&mut self) -> Reply {
        let reply = self.ask("POST", "/v1/demo/member", Some(json!({})), None).await;
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        self.token = Some(reply.body["access_token"].as_str().unwrap().into());
        reply
    }
    async fn get(&mut self, path: &str) -> Value {
        let reply = self.mine("GET", path, Value::Null).await;
        assert_eq!(reply.status, 200, "{path}: {:?}", reply.body);
        reply.body
    }
    async fn mine(&mut self, method: &str, path: &str, body: Value) -> Reply {
        let token = self.token.clone();
        self.ask(method, &format!("/v1/demo/me{path}"), (!body.is_null()).then_some(body), token.as_deref()).await
    }
    async fn place(&self, main: &App) -> App {
        let places = Places::new(main.clone(), 2, 1);
        let secret = &self.cookies.iter().find(|c| c.0 == "harbor-visit").unwrap().1;
        places.app(places.find(secret).await.unwrap().unwrap())
    }
}

async fn end(main: &App) {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.place").fetch_all(&main.pool).await.unwrap();
    for name in names {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))).execute(&main.pool).await.unwrap();
    }
}

/// Who the member of a copy is, since when, and what they came to, so that a red run explains itself.
async fn came_to(place: &App, me: Uuid) -> Value {
    sqlx::query_scalar(
        "SELECT jsonb_build_object('today', now(), 'member', p.first_name || ' ' || p.last_name, 'club', c.name,
           'memberships', (SELECT jsonb_agg(jsonb_build_object('plan', l.name, 'since', m.starts_on, 'state', m.state)) FROM memberships.membership_person mp
             JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan l ON l.id = m.plan_id WHERE mp.person_id = p.id),
           'came_to', (SELECT jsonb_agg(jsonb_build_object('class', a.name, 'at', s.starts_at, 'state', b.state) ORDER BY s.starts_at) FROM bookings.booking b
             JOIN bookings.session s ON s.id = b.session_id JOIN bookings.activity a ON a.id = s.activity_id WHERE b.person_id = p.id))
         FROM people.person p JOIN platform.club c ON c.id = p.home_club_id WHERE p.id = $1",
    )
    .bind(me)
    .fetch_one(&place.pool)
    .await
    .unwrap()
}

/// Three days on, which is another day of the week. The machine is thrown away after the run.
fn clock() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let at = format!("@{}", (chrono::Utc::now() + chrono::Duration::days(3)).timestamp());
        assert!(std::process::Command::new("sudo").args(["date", "-s", &at]).status().unwrap().success());
    });
}

/// Not a class about to start, whose booking or waitlist closes while the test looks at it.
fn later(class: &Value) -> bool {
    let starts: chrono::DateTime<chrono::Utc> = class["starts_at"].as_str().unwrap().parse().unwrap();
    starts > chrono::Utc::now() + chrono::Duration::hours(26)
}

/// The classes that for_all in demo_member.rs could take, and what stands in the way of the others.
async fn both(a: &mut Visitor) -> (usize, Vec<Value>) {
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let days = a.get(&format!("/classes?club_id={club}")).await;
    let has = a.get("/bookings?limit=100").await.to_string();
    let me = a.get("").await["id"].clone();
    let (mut n, mut why) = (0, Vec::new());
    for c in days["classes"].as_array().unwrap().iter().filter(|c| c["state"] == "open" && later(c)) {
        let cover = a.get(&format!("/classes/{}/cover", c["id"].as_str().unwrap())).await;
        let free: Vec<Value> = cover.as_array().unwrap().iter().filter(|p| p["covered"] == true).map(|p| p["person_id"].clone()).collect();
        let theirs = has.contains(c["id"].as_str().unwrap());
        if free.len() >= 2 && free.contains(&me) {
            if theirs { why.push(json!([c["name"], c["starts_at"], "somebody of the family has it"])) } else { n += 1 }
        }
    }
    (n, why)
}

/// Draws five members of one filling, each from what is left.
async fn draws(pool: PgPool, n: usize) {
    clock();
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let place = a.place(&main).await;
    let mut none = 0;
    for turn in 0..5 {
        let began = std::time::Instant::now();
        let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
        let took = began.elapsed().as_millis();
        let me: Uuid = a.get("").await["id"].as_str().unwrap().parse().unwrap();
        let usual = a.get("/usual-classes").await.as_array().unwrap().len();
        let booked = a.get("/bookings?limit=100").await["bookings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["person_id"] == json!(me) && b["state"] != "cancelled")
            .count();
        let papers = a.get("/documents").await.to_string().matches("person_id").count();
        let who = came_to(&place, me).await;
        let (together, why) = both(&mut a).await;
        let plans = a.get("/memberships").await;
        let plan = plans.as_array().unwrap().iter().find(|m| m["pays"] == json!(true) && m["state"] == "active").cloned().unwrap_or_default();
        let ways = a.get(&format!("/memberships/{}/options", plan["id"].as_str().unwrap())).await;
        let (freeze, leave) = (!ways["freeze"].is_null(), !ways["cancel"]["first_last_day"].is_null());
        let kids = a.get("/household").await.as_array().unwrap().len();
        let owes = a.get("/balance").await.as_array().unwrap().iter().any(|b| b["owes_minor"].as_i64().unwrap() > 0);
        let line = a.get("/bookings?limit=100").await.to_string().matches("\"waiting\"").count();
        // Whoever is drawn first is the one a visitor gets. The others show what is left once the best are gone.
        let all = usual > 0 && together > 0 && freeze && leave && kids > 0 && owes && (turn > 0 || papers > 0);
        none += usize::from(!all);
        use std::io::Write;
        writeln!(std::io::stderr(), "DRAW {n}.{turn} took={took} usual={usual} together={together} papers={papers} booked={booked} line={line} freeze={freeze} leave={leave} kids={kids} owes={owes} {}", if all { format!("{} {}", who["member"], who["memberships"]) } else { json!([why, who]).to_string() }).unwrap();
        sqlx::query("UPDATE people.person SET home_club_id = NULL WHERE id = $1").bind(me).execute(&place.pool).await.unwrap();
        sqlx::query("DELETE FROM platform.import_record WHERE file = 'member' AND source_key = 'member'").execute(&place.pool).await.unwrap();
    }
    end(&main).await;
    assert_eq!(none, 0, "members without something the demo shows");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_0(pool: PgPool) {
    draws(pool, 0).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_1(pool: PgPool) {
    draws(pool, 1).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_2(pool: PgPool) {
    draws(pool, 2).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_3(pool: PgPool) {
    draws(pool, 3).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_4(pool: PgPool) {
    draws(pool, 4).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_5(pool: PgPool) {
    draws(pool, 5).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_6(pool: PgPool) {
    draws(pool, 6).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn draw_7(pool: PgPool) {
    draws(pool, 7).await;
}
