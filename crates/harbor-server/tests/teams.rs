//! A server with many teams: how one is made, and that nothing reaches from one into another.
//! docs/hosted-doors.md names the test for each way in.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;
#[allow(dead_code)]
mod routes;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, header};
use chrono::Datelike;
use common::desk::{Place, agrees, id, place_in};
use common::provider::{self, CLIENT, Provider};
use common::{Client, Reply, actor, day, folder, shape};
use futures_util::future::join_all;
use harbor::address::Address;
use harbor::app::{App, Job, Work};
use harbor::connectors::{PRETEND_KEY, add_the_pretend_one};
use harbor::directory::{self, Accounts, Answer, Directory, Keep, Question, Trouble, TroubleKind};
use harbor::files::Files;
use harbor::hosted::teams::address::Base;
use harbor::hosted::teams::front::{self, Hostname};
use harbor::hosted::teams::operator::{Ask, Told};
use harbor::hosted::teams::{self, Found, Login, Parts, Team, Teams};
use harbor::imports::run_folder;
use harbor::reader::outside::{self, Outside};
use harbor::signin::PasswordPage;
use harbor::{auth, db};
use harbor_core::format::{HARBOR_SOURCE, MANIFEST, manifest};
use http_body_util::BodyExt;
use routes::Asks::{ItsOwnKey, Nothing};
use routes::NOBODY;
use serde_json::{Value, json};
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

const BASE: &str = "app.example.com";
const TERMS: &str = "https://example.com/terms";
const SECRET: &str = "the secret of this server";

struct Server {
    main: App,
    teams: Arc<Teams>,
    routes: Router,
}

impl Server {
    async fn new(pool: PgPool) -> Self {
        Self::of(common::app(pool)).await
    }

    async fn of(main: App) -> Self {
        Self::with(main, true).await
    }

    async fn with(main: App, sign_up: bool) -> Self {
        let parts = Parts {
            base: Base::new(BASE).unwrap(),
            login: Login::Secret(SECRET.into()),
            files_of: teams::one_store(main.files.clone()),
            directory: main.directory.clone(),
            connections: 4,
            most: 4,
            other_server: None,
            jobs: false,
            sign_up,
            terms: Some(TERMS.into()),
            main: main.clone(),
        };
        let teams = Teams::new(parts);
        teams.keep().await.unwrap();
        Self { main, routes: front::router(teams.clone()), teams }
    }

    /// Makes a team the way a person does, and goes in as its owner.
    async fn team(&self, address: &str, owner: &str) -> Visitor {
        let mut v = self.visitor();
        v.prove(owner).await;
        let r = v
            .at(BASE)
            .post(
                "/v1/hosting/teams",
                json!({ "name": format!("Club {address}"), "country": "NL", "address": address, "your_name": "Ada Moss", "agreed": true }),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.body["state"], "open");
        self.teams.keep().await.unwrap();
        v.go_in(r.body["id"].as_str().unwrap()).await;
        v
    }

    fn visitor(&self) -> Visitor {
        Visitor {
            routes: self.routes.clone(),
            files: self.main.files.clone(),
            host: BASE.into(),
            from: "192.0.2.1".into(),
            jars: HashMap::new(),
            extra: vec![],
        }
    }

    async fn found(&self, address: &str) -> Arc<Team> {
        match self.teams.at(&format!("{address}.{BASE}")).await.unwrap() {
            Found::Team(team) => team,
            _ => panic!("{address} is not open"),
        }
    }

    /// Harbor for one team, as its requests get it.
    async fn app(&self, address: &str) -> App {
        self.teams.app(self.found(address).await).await.unwrap()
    }

    /// Users and databases belong to the whole server, so they are taken away again.
    async fn end(self) {
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.team_database").fetch_all(&self.main.pool).await.unwrap();
        for name in names {
            for sql in [format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"), format!("DROP ROLE IF EXISTS {name}")] {
                sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&self.main.pool).await.unwrap();
            }
        }
    }
}

/// A browser: cookies stay with the host that set them.
struct Visitor {
    routes: Router,
    files: Files,
    host: String,
    from: String,
    jars: HashMap<String, BTreeMap<String, String>>,
    extra: Vec<(String, String)>,
}

impl Visitor {
    fn at(&mut self, host: &str) -> &mut Self {
        self.host = if host.contains('.') { host.into() } else { format!("{host}.{BASE}") };
        self
    }

    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> Reply {
        self.send_bytes(method, path, body.map_or(vec![], |b| b.to_string().into_bytes())).await
    }

    async fn send_bytes(&mut self, method: &str, path: &str, body: Vec<u8>) -> Reply {
        let mut r = Request::builder().method(method).uri(path).header("x-harbor-request", "1").header("content-type", "application/json");
        let jar = self.jars.entry(self.host.clone()).or_default();
        if !jar.is_empty() {
            r = r.header(header::COOKIE, jar.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; "));
        }
        for (n, v) in &self.extra {
            r = r.header(n, v);
        }
        let mut r = r.body(Body::from(body)).unwrap();
        r.extensions_mut().insert(Hostname(self.host.clone()));
        r.extensions_mut().insert(Address(self.from.clone()));
        let (parts, body) = self.routes.clone().oneshot(r).await.unwrap().into_parts();
        for cookie in parts.headers.get_all(header::SET_COOKIE) {
            let text = cookie.to_str().unwrap();
            assert!(!text.to_lowercase().contains("domain="), "a cookie must stay with its host: {text}");
            let (name, value) = text.split(';').next().unwrap().split_once('=').unwrap();
            if value.is_empty() {
                jar.remove(name)
            } else {
                jar.insert(name.into(), value.into())
            };
        }
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        Reply { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes }
    }
    async fn get(&mut self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }
    async fn post(&mut self, path: &str, body: Value) -> Reply {
        self.send("POST", path, Some(body)).await
    }

    /// The full names in the list of people, as asked for.
    async fn people(&mut self, ask: &str) -> Vec<String> {
        let r = self.get(&format!("/v1/people{ask}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body["people"].as_array().unwrap().iter().map(|p| format!("{} {}", p["first_name"].as_str().unwrap(), p["last_name"].as_str().unwrap())).collect()
    }

    /// Asks for a link at the front door and opens the one that is mailed.
    async fn prove(&mut self, email: &str) {
        let r = self.at(BASE).post("/v1/hosting/links", json!({ "email": email })).await;
        assert_eq!(r.status, 202, "{}", r.body);
        let token =
            mails(&self.files, &email.trim().to_lowercase()).await.last().unwrap().split_once("/#").unwrap().1.split_whitespace().next().unwrap().to_string();
        assert_eq!(self.post("/v1/hosting/session", json!({ "token": token })).await.status, 204);
        assert_eq!(self.post("/v1/hosting/session", json!({ "token": token })).await.status, 401, "a link works once");
    }

    /// Follows the way in that the front door gives.
    async fn go_in(&mut self, id: &str) -> String {
        let r = self.at(BASE).post(&format!("/v1/hosting/teams/{id}/enter"), json!({})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let url = r.body["url"].as_str().unwrap().to_string();
        if let Some((page, token)) = url.split_once("/sign-in#") {
            self.at(page.strip_prefix("https://").unwrap());
            assert_eq!(self.post("/v1/session", json!({ "token": token })).await.status, 204);
        }
        url
    }

    fn cookies_of(&self, address: &str) -> BTreeMap<String, String> {
        self.jars[&format!("{address}.{BASE}")].clone()
    }
}

fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(400, 200, image::Rgb([12, 90, 90])).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Sends an image the way a browser does, and gives its id.
async fn send_image(v: &mut Visitor) -> String {
    let r = v.post("/v1/content/images", json!({ "name": "pool.png", "size": png().len(), "alt": "The pool" })).await;
    assert!(r.status.is_success(), "{}", r.body);
    let id = r.body["id"].as_str().unwrap().to_string();
    assert_eq!(v.send_bytes("PUT", r.body["url"].as_str().unwrap(), png()).await.status, 204);
    let r = v.post(&format!("/v1/content/images/{id}/finish"), json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    id
}

/// What a team says about its first club, with an image.
async fn about(v: &mut Visitor, image: &str) -> Value {
    let club = v.get("/v1/clubs").await.body[0]["id"].clone();
    json!({ "name": "Harbour", "clubs": [club], "image": image })
}

/// Writes something nobody has to approve and publishes it, from a day on or at once, and gives its id.
async fn tell(v: &mut Visitor, kind: &str, values: Value, on: Option<chrono::NaiveDate>) -> String {
    let r = v.post("/v1/content", json!({ "kind": kind, "values": values })).await;
    assert!(r.status.is_success(), "{}", r.body);
    let id = r.body["id"].as_str().unwrap().to_string();
    let draft = v.get(&format!("/v1/content/{id}")).await.body["draft"]["version"].clone();
    v.extra.push(("if-match".into(), format!("\"{draft}\"")));
    let r = v.post(&format!("/v1/content/{id}/publish"), json!({ "starts_on": on })).await;
    v.extra.pop();
    assert!(r.status.is_success(), "{}", r.body);
    id
}

/// What was mailed to somebody, oldest first.
async fn mails(files: &Files, to: &str) -> Vec<String> {
    let Files::Folder(folder) = files else { panic!("tests keep files in a folder") };
    common::whole(&folder.join("mail/requests"))
        .iter()
        .map(|p| serde_json::from_slice::<Value>(&std::fs::read(p).unwrap()).unwrap())
        .filter(|m| m["to"] == to)
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect()
}

/// Puts one person called this into a team, with a membership's worth of files around them.
async fn bring(app: &App, last_name: &str) {
    let people = format!("id,first_name,last_name,birth_date\nP1,Cleo,{last_name},1990-05-06\n");
    let done = run_folder(app, &folder(&[("people", &people)]), "old", false, &actor()).await.unwrap();
    assert!(done.failure.is_none(), "{:?}", done.failure);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_makes_a_team_and_is_in_it(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut v = s.visitor();
    assert_eq!(v.get("/v1/hosting/session").await.status, 401);
    v.prove(" Ada@Example.com ").await;
    let me = v.get("/v1/hosting/session").await.body;
    assert_eq!((&me["email"], &me["base"], &me["teams"]), (&json!("ada@example.com"), &json!(BASE), &json!([])));

    assert_eq!(v.get("/v1/hosting/addresses/Tidewater").await.body["address"], "tidewater");
    for (bad, field) in [
        (json!({ "name": "T", "country": "NL", "address": "admin", "your_name": "Ada", "agreed": true }), "address"),
        (json!({ "name": " ", "country": "NL", "address": "tidewater", "your_name": "Ada", "agreed": true }), "name"),
        (json!({ "name": "T", "country": "nl", "address": "tidewater", "your_name": "Ada", "agreed": true }), "country"),
        (json!({ "name": "T", "country": "NL", "address": "tidewater", "your_name": "", "agreed": true }), "your_name"),
    ] {
        let r = v.post("/v1/hosting/teams", bad).await;
        assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!(field)), "{}", r.body);
    }
    let r = v.post("/v1/hosting/teams", json!({ "name": "Tidewater", "country": "NL", "address": "tidewater", "your_name": "Ada Moss", "agreed": true })).await;
    // The answer may be lost on the way. Pressing again leads to the same team, and does not say that somebody has the address.
    let second =
        v.post("/v1/hosting/teams", json!({ "name": "Tidewater", "country": "NL", "address": "tidewater", "your_name": "Ada Moss", "agreed": true })).await;
    assert_eq!((second.status.as_u16(), &second.body["id"]), (201, &r.body["id"]), "{}", second.body);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.team").fetch_one(&s.main.pool).await.unwrap(), 1);
    assert_eq!((r.status.as_u16(), &r.body["state"], &r.body["host"]), (201, &json!("open"), &json!("tidewater.app.example.com")), "{}", r.body);
    let id = r.body["id"].as_str().unwrap().to_string();
    // The address is taken now, and so is one that looks like it.
    let mut other = s.visitor();
    other.prove("ben@example.com").await;
    for name in ["tidewater", "t1dewater", "tide-water"] {
        assert_eq!(other.get(&format!("/v1/hosting/addresses/{name}")).await.status, 422, "{name}");
        let r = other.post("/v1/hosting/teams", json!({ "name": "X", "country": "NL", "address": name, "your_name": "Ben", "agreed": true })).await;
        assert_eq!(r.status, 422, "{name}");
    }
    // Somebody else's team is not there for them.
    for (method, path) in
        [("GET", format!("/v1/hosting/teams/{id}")), ("POST", format!("/v1/hosting/teams/{id}/enter")), ("POST", format!("/v1/hosting/teams/{NOBODY}/enter"))]
    {
        assert_eq!(other.send(method, &path, Some(json!({}))).await.status, 404, "{path}");
    }

    let url = v.go_in(&id).await;
    assert!(url.starts_with("https://tidewater.app.example.com/sign-in#"), "{url}");
    let me = v.get("/v1/session").await.body;
    assert_eq!((&me["name"], &me["team"]), (&json!("Ada Moss"), &json!("Tidewater")));
    assert!(me["permissions"]["settings.manage"].is_null() && me["permissions"].get("settings.manage").is_some());
    assert_eq!(v.get("/v1/session/options").await.body["team"], "Tidewater");
    // By a link only the first time. After that it is the sign-in page of the team.
    assert_eq!(v.go_in(&id).await, "https://tidewater.app.example.com");

    // They begin with a club.
    v.at("tidewater");
    let club = json!({ "name": "Tidewater North", "time_zone": "Europe/Amsterdam", "currency": "EUR", "country": "NL" });
    assert_eq!(v.post("/v1/clubs", club.clone()).await.status, 201);
    assert_eq!(v.post("/v1/clubs", club).await.status, 409);
    assert_eq!(v.get("/v1/clubs").await.body[0]["name"], "Tidewater North");
    let log = v.get("/v1/audit-log").await.body.to_string();
    assert!(log.contains("team.made") && log.contains("club.added"), "{log}");
    // Whoever runs the server updates it.
    assert_eq!(v.get("/v1/updates").await.status, 403);
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_front_door_does_not_say_who_has_an_account(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    let mut v = s.visitor();
    v.from = "192.0.2.7".into();
    let known = v.post("/v1/hosting/links", json!({ "email": "ada@example.com" })).await;
    let unknown = v.post("/v1/hosting/links", json!({ "email": "nobody@example.com" })).await;
    assert_eq!((known.status, &known.bytes), (unknown.status, &unknown.bytes));
    let without_link = |t: &String| t.lines().filter(|l| !l.starts_with("https://")).collect::<Vec<_>>().join("\n");
    let (a, b) = (mails(&s.main.files, "ada@example.com").await, mails(&s.main.files, "nobody@example.com").await);
    assert_eq!(without_link(a.last().unwrap()), without_link(b.last().unwrap()));

    // An inbox is not filled, and that is not said either.
    for _ in 0..8 {
        assert_eq!(v.post("/v1/hosting/links", json!({ "email": "nobody@example.com" })).await.status, 202);
    }
    assert_eq!(mails(&s.main.files, "nobody@example.com").await.len(), 5);
    for n in 0..10 {
        v.post("/v1/hosting/links", json!({ "email": format!("n{n}@example.com") })).await;
    }
    assert_eq!(v.post("/v1/hosting/links", json!({ "email": "more@example.com" })).await.status, 429);
    // Another site's page can do none of it, and no line can be added to the head of an email.
    let r = Request::post("/v1/hosting/links").header("content-type", "application/json").body(Body::from(r#"{"email":"x@example.com"}"#)).unwrap();
    let (mut parts, body) = r.into_parts();
    parts.extensions.insert(Hostname(BASE.into()));
    assert_eq!(s.routes.clone().oneshot(Request::from_parts(parts, body)).await.unwrap().status(), 403);
    let mut w = s.visitor();
    for bad in ["x@example.com\nBcc: y@example.com", "x@example.com, y@example.com", "x", "<x@example.com>"] {
        assert_eq!(w.post("/v1/hosting/links", json!({ "email": bad })).await.status, 422, "{bad}");
    }
    // Emails are kept there only as hashes.
    let kept: Vec<String> = sqlx::query_scalar("SELECT email_hash FROM platform.team_person").fetch_all(&s.main.pool).await.unwrap();
    assert!(kept.len() == 1 && !kept[0].contains('@'));
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_in_two_teams_goes_from_one_to_the_other(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut ada = s.team("tidewater", "ada@example.com").await;
    let mut ben = s.team("saltmarsh", "ben@example.com").await;
    // Ben is invited to Ada's team, and finds it at the front door.
    let roles = ada.at("tidewater").get("/v1/roles").await.body;
    let desk = roles["roles"].as_array().unwrap().iter().find(|r| r["name"] == "Front desk").unwrap()["id"].clone();
    let invite = json!({ "name": "Ben Reed", "email": "ben@example.com", "way": "link", "roles": [{ "role_id": desk, "clubs": null }] });
    let r = ada.post("/v1/staff", invite).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let list = ben.at(BASE).get("/v1/hosting/session").await.body["teams"].clone();
    let names: Vec<&str> = list.as_array().unwrap().iter().map(|t| t["host"].as_str().unwrap()).collect();
    assert_eq!(names, ["saltmarsh.app.example.com", "tidewater.app.example.com"]);
    // Being let in as an owner is for owners. Ben is shown the sign-in page of the team.
    let tidewater = list[1]["id"].as_str().unwrap().to_string();
    assert_eq!(ben.go_in(&tidewater).await, "https://tidewater.app.example.com");

    let (token, _) = auth::sign_in_link(&s.app("tidewater").await.pool, "ben@example.com", "Ben Reed").await.unwrap();
    assert_eq!(ben.at("tidewater").post("/v1/session", json!({ "token": token })).await.status, 204);
    // Two sessions side by side, each with its own rights.
    assert_eq!(ben.at("tidewater").get("/v1/staff").await.status, 403);
    assert_eq!(ben.at("saltmarsh").get("/v1/staff").await.status, 200);
    assert_eq!(ben.at("saltmarsh").send("DELETE", "/v1/session", None).await.status, 200);
    assert_eq!(ben.at("tidewater").get("/v1/session").await.status, 200);

    // When Ada takes the access away again, the front door forgets it too.
    let id = r.body["id"].as_str().unwrap();
    let version = ada.at("tidewater").get("/v1/staff").await.body.as_array().unwrap().iter().find(|m| m["id"] == id).unwrap()["version"].clone();
    ada.extra = vec![("if-match".into(), format!("\"{version}\""))];
    assert_eq!(ada.send("PATCH", &format!("/v1/staff/{id}"), Some(json!({ "off": true }))).await.status, 200);
    assert_eq!(ben.at("tidewater").get("/v1/session").await.status, 401);
    assert_eq!(ben.at(BASE).get("/v1/hosting/session").await.body["teams"].as_array().unwrap().len(), 1);
    s.end().await;
}

/// Every route there is, asked at one team with everything that opens another.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_route_opens_for_the_login_or_the_key_of_another_team(pool: PgPool) {
    let s = Server::new(pool).await;
    let a = s.team("tidewater", "ada@example.com").await;
    let b = s.team("saltmarsh", "ben@example.com").await;
    let key = common::a_key(&s.app("tidewater").await.pool, auth::PERMISSIONS).await;

    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut there = BTreeMap::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, about) in methods.as_object().unwrap() {
            let path = path.replace("{id}", NOBODY).replace("{rule}", NOBODY).replace("{other}", NOBODY).replace("{width}", "320");
            there.insert(about["operationId"].as_str().unwrap().to_string(), (method.to_uppercase(), path));
        }
    }
    let (mut session, mut by_key) = (s.visitor(), s.visitor());
    session.jars.insert(format!("saltmarsh.{BASE}"), a.cookies_of("tidewater"));
    for v in [&mut session, &mut by_key] {
        v.extra = vec![("if-match".into(), "\"1\"".into())];
    }
    by_key.extra.push(("x-api-key".into(), key));
    // Nobody changes roles here the way a visitor of the demo does, not even an owner of the team.
    let mut owner = s.visitor();
    owner.jars.insert(format!("tidewater.{BASE}"), a.cookies_of("tidewater"));
    for v in [&mut owner, &mut session, &mut by_key] {
        for team in ["tidewater", "saltmarsh"] {
            for path in ["/v1/demo", "/v1/demo/staff", "/v1/demo/member", "/v1/demo/me", "/v1/demo/me/bookings"] {
                assert_eq!(v.at(team).post(path, json!({ "as": "administrator" })).await.status, 404, "{path} at {team}");
            }
        }
    }
    let before = everything(&s.app("saltmarsh").await.pool).await;
    let mut asked = 0;
    for (name, asks, body) in routes::all() {
        let (method, path) = &there[name];
        if asks == Nothing || path.starts_with("/v1/updates") {
            continue;
        }
        let path = body.as_str().map_or(path.clone(), |q| format!("{path}?{q}"));
        let body = (method != "GET").then_some(body);
        let closed = front::CLOSED.contains(&path.split('/').nth(2).unwrap());
        for v in [&mut session, &mut by_key] {
            let r = v.at("saltmarsh").send(method, &path, body.clone()).await;
            if closed {
                assert_eq!(r.status, 404, "{name}: {}", r.body);
            } else if asks == ItsOwnKey {
                assert_eq!(r.status, 401, "{name}: {}", r.body);
            } else {
                assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("signed_out")), "{name}: {}", r.body);
            }
            // The front door and an address of nobody have none of these at all.
            for host in [BASE, "nobody", "tidewater.saltmarsh.app.example.com", "example.com", ""] {
                v.host = if host == "nobody" { format!("nobody.{BASE}") } else { host.into() };
                assert_eq!(v.send(method, &path, body.clone()).await.status, 404, "{name} at {host}");
            }
        }
        asked += 1;
    }
    assert!(asked > 100, "{asked}");
    assert_eq!(everything(&s.app("saltmarsh").await.pool).await, before);
    // The same login and key do open their own team, so it was the wall and not a mistake that said no.
    session.jars.insert(format!("tidewater.{BASE}"), a.cookies_of("tidewater"));
    assert_eq!(session.at("tidewater").get("/v1/people").await.status, 200);
    assert_eq!(by_key.at("tidewater").get("/v1/people").await.status, 200);
    // Members and other websites have no address in it, whoever asks.
    for (method, path) in common::closed(NOBODY.parse().unwrap()) {
        for v in [&mut session, &mut by_key] {
            let r = v.at("tidewater").send(&method, &path, (method != "GET").then(|| json!({ "email": "ada@example.com" }))).await;
            assert_eq!(r.status, 404, "{method} {path}: {}", r.body);
        }
    }
    drop(b);
    s.end().await;
}

/// How many rows each table has.
async fn everything(pool: &PgPool) -> Vec<(String, i64)> {
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname IN ('platform', 'people', 'catalog', 'memberships', 'billing', 'bookings', 'access', 'desk', 'documents', 'messages', 'members') ORDER BY 1")
            .fetch_all(pool)
            .await
            .unwrap();
    let mut out = Vec::new();
    for t in tables {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {t}"))).fetch_one(pool).await.unwrap();
        out.push((t, n));
    }
    out
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn links_files_jobs_events_and_exports_stay_in_their_team(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    let (of_a, of_b) = (s.app("tidewater").await, s.app("saltmarsh").await);
    bring(&of_a, "Alderton").await;
    bring(&of_b, "Birchwood").await;
    // Search.
    a.at("tidewater");
    b.at("saltmarsh");
    for (own, mine, other) in [(&mut a, "Alderton", "Birchwood"), (&mut b, "Birchwood", "Alderton")] {
        assert_eq!(own.people("").await, [format!("Cleo {mine}")]);
        assert_eq!(own.people(&format!("?search={mine}")).await, [format!("Cleo {mine}")]);
        assert_eq!(own.people(&format!("?search={other}")).await, Vec::<String>::new());
        assert_eq!(own.people("?search=Cleo").await, [format!("Cleo {mine}")]);
    }

    // A sign-in link.
    let (token, _) = auth::sign_in_link(&of_a.pool, "ada@example.com", "Ada Moss").await.unwrap();
    assert_eq!(b.at("saltmarsh").post("/v1/session", json!({ "token": token })).await.status, 401);
    // A link of the front door is not one of a team, and the other way around.
    assert_eq!(b.at(BASE).post("/v1/hosting/session", json!({ "token": token })).await.status, 401);

    // An export: its record, its job and its file.
    let r = a.at("tidewater").post("/v1/exports", json!({})).await;
    assert_eq!(r.status, 202);
    let export = r.body["id"].as_str().unwrap().to_string();
    let id: Uuid = export.parse().unwrap();
    // Asked of the wrong team, the job finds nothing to write and leaves nothing behind.
    of_b.run(Job::Export(id), None).await.unwrap();
    of_b.files.remove(&format!("exports/{id}.zip")).await.unwrap();
    of_a.run(Job::Export(id), None).await.unwrap();
    for path in [format!("/v1/exports/{export}"), format!("/v1/exports/{export}/file")] {
        assert_eq!(a.at("tidewater").get(&path).await.status, 200, "{path}");
        assert_eq!(b.at("saltmarsh").get(&path).await.status, 404, "{path}");
    }
    let file = a.at("tidewater").get(&format!("/v1/exports/{export}/file")).await;
    let named = file.headers["content-disposition"].to_str().unwrap();
    assert!(named.contains("harbor-tidewater-"), "{named}");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(file.bytes)).unwrap();
    let mut people = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("people.csv").unwrap(), &mut people).unwrap();
    assert!(people.contains("Alderton") && !people.contains("Birchwood"));
    let key = format!("exports/{id}.zip");
    assert!(of_a.files.get(&key).await.unwrap().is_some() && of_b.files.get(&key).await.unwrap().is_none());
    let its_team = of_a.team.as_ref().unwrap().id;
    for climb in [format!("exports/../{its_team}/{id}.zip"), format!("exports/{its_team}/{id}.zip"), format!("../exports/{its_team}/{id}.zip")] {
        assert!(!matches!(of_b.files.get(&climb).await, Ok(Some(_))), "{climb}");
    }

    // Events say whose they are and lie in a place of their own.
    let Files::Folder(folder) = &s.main.files else { unreachable!() };
    for (app, mine) in [(&of_a, "Alderton"), (&of_b, "Birchwood")] {
        let team = app.team.as_ref().unwrap().id;
        let lines = read_all(&folder.join("events").join(team.to_string()));
        assert!(!lines.is_empty(), "{mine}");
        for line in lines.lines() {
            let event: Value = serde_json::from_str(line).unwrap();
            assert_eq!(event["team"], json!(team));
            let wrong = Uuid::now_v7();
            assert!(harbor::events::of_team(&format!("events/{team}/x"), &event).is_ok());
            assert!(harbor::events::of_team(&format!("events/{wrong}/x"), &event).is_err());
        }
    }
    assert_eq!(std::fs::read_dir(folder.join("events")).unwrap().count(), 2);

    // Imports, which hold whole files of people.
    let batch = a.at("tidewater").post("/v1/imports", json!({ "files": [{ "name": "people.csv", "size": 10 }] })).await;
    assert_eq!(batch.status, 201, "{}", batch.body);
    let batch = batch.body["id"].as_str().unwrap().to_string();
    assert_eq!(a.get(&format!("/v1/imports/{batch}")).await.status, 200);
    assert_eq!(b.at("saltmarsh").get(&format!("/v1/imports/{batch}")).await.status, 404);
    assert_eq!(b.send("PUT", &format!("/v1/imports/{batch}/files/0"), Some(json!({}))).await.status, 404);

    // How a club was before it moved, and a delivery that did not come.
    of_a.files.put("moves/1/2.json", b"before".to_vec()).await.unwrap();
    assert_eq!(of_b.files.get("moves/1/2.json").await.unwrap(), None);
    sqlx::query("INSERT INTO platform.feed (id, source, every_minutes, created_at) VALUES ($1, 'old-system', 60, now() - interval '1 day')")
        .bind(Uuid::now_v7())
        .execute(&of_a.pool)
        .await
        .unwrap();
    for (app, late) in [(&of_a, 1), (&of_b, 0)] {
        app.run(Job::Tidy, None).await.unwrap();
        let told: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.outbox_event WHERE type = 'import.late'").fetch_one(&app.pool).await.unwrap();
        assert_eq!(told, late);
    }
    s.end().await;
}

fn read_all(folder: &std::path::Path) -> String {
    let mut out = String::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten() {
        let path = entry.unwrap().path();
        out += &if path.is_dir() { read_all(&path) } else { std::fs::read_to_string(path).unwrap() };
    }
    out
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_team_publishes_is_shown_only_at_its_own_address(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    let (of_a, of_b) = (s.app("tidewater").await, s.app("saltmarsh").await);
    bring(&of_a, "Alderton").await;
    bring(&of_b, "Birchwood").await;

    // Sent to the wrong team, a file is not taken in.
    let asked = a.at("tidewater").post("/v1/content/images", json!({ "name": "pool.png", "size": png().len(), "alt": "The pool" })).await.body;
    assert_eq!(b.at("saltmarsh").send_bytes("PUT", asked["url"].as_str().unwrap(), png()).await.status, 404);
    let image = send_image(&mut a).await;
    let says = about(&mut a, &image).await;
    let record = tell(&mut a, "club_details", says, None).await;
    let open = format!("/v1/published/images/{image}/320");
    let mut guest = s.visitor();
    let seen = guest.at("tidewater").get(&open).await;
    assert_eq!((seen.status.as_u16(), seen.headers["content-type"].to_str().unwrap()), (200, "image/jpeg"));
    for host in ["saltmarsh", BASE, "nobody"] {
        assert_eq!(guest.at(host).get(&open).await.status, 404, "{host}");
    }
    for path in [format!("/v1/content/{record}"), format!("/v1/content/{record}/history"), format!("/v1/content/images/{image}/320")] {
        assert_eq!(a.get(&path).await.status, 200, "{path}");
        assert_eq!(b.get(&path).await.status, 404, "{path}");
    }
    // Nor can another team put it into a record of its own.
    let says = about(&mut b, &image).await;
    let r = b.post("/v1/content", json!({ "kind": "club_details", "values": says })).await;
    if r.status.is_success() {
        let id = r.body["id"].as_str().unwrap().to_string();
        let draft = b.get(&format!("/v1/content/{id}")).await.body["draft"]["version"].clone();
        b.extra.push(("if-match".into(), format!("\"{draft}\"")));
        assert!(b.post(&format!("/v1/content/{id}/publish"), json!({})).await.status.is_client_error());
        b.extra.pop();
    }
    assert_eq!(guest.at("saltmarsh").get(&open).await.status, 404);
    let Files::Folder(folder) = &s.main.files else { unreachable!() };
    let its_team = of_a.team.as_ref().unwrap().id.to_string();
    let teams: Vec<_> = std::fs::read_dir(folder.join("images")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(teams, [its_team]);

    // The hourly work of each team says when its own day has come.
    let later = chrono::Utc::now().date_naive() + chrono::Days::new(20);
    for app in [&of_a, &of_b] {
        sqlx::query("UPDATE catalog.kind SET ended = false WHERE code = 'form'").execute(&app.pool).await.unwrap();
    }
    for v in [&mut a, &mut b] {
        tell(v, "form", json!({ "name": "Summer", "questions": [{ "question": "Can you swim?", "answer": "yes_no" }] }), Some(later)).await;
    }
    let begun = async |app: &App| {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.outbox_event WHERE type = 'content.in_effect'").fetch_one(&app.pool).await.unwrap()
    };
    let (before_a, before_b) = (begun(&of_a).await, begun(&of_b).await);
    sqlx::query("UPDATE catalog.due SET starts_on = starts_on - 30").execute(&of_a.pool).await.unwrap();
    s.teams.tidy_all().await.unwrap();
    assert_eq!((begun(&of_a).await, begun(&of_b).await), (before_a + 1, before_b));
    s.end().await;
}

/// The walls hold also when the program in front of them is wrong.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_user_of_a_team_can_enter_no_other_database(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    s.team("saltmarsh", "ben@example.com").await;
    let (a, b) = (s.app("tidewater").await, s.app("saltmarsh").await);
    let name = async |app: &App| sqlx::query_scalar::<_, String>("SELECT current_database()::text").fetch_one(&app.pool).await.unwrap();
    let (of_a, of_b, main) = (name(&a).await, name(&b).await, name(&s.main).await);
    assert!(of_a != of_b && of_a != main);
    let as_a = a.pool.connect_options().as_ref().clone();
    for other in [&of_b, &main] {
        let refused = PgConnection::connect_with(&as_a.clone().database(other)).await.unwrap_err().to_string();
        assert!(refused.contains("permission denied for database"), "{other}: {refused}");
    }
    // Nor become the other user, make a database, or read what the server's owner can.
    for sql in [
        format!("SET ROLE {of_b}"),
        "SET ROLE harbor".into(),
        "CREATE DATABASE x".into(),
        "CREATE ROLE x".into(),
        "SELECT rolpassword FROM pg_authid".into(),
        "SELECT pg_read_file('/etc/passwd')".into(),
        "CREATE TABLE platform.x (a int)".into(),
        "UPDATE platform.audit_log SET action = 'x'".into(),
        "DELETE FROM billing.ledger_entry".into(),
    ] {
        assert!(sqlx::query(sqlx::AssertSqlSafe(sql.clone())).execute(&a.pool).await.is_err(), "{sql}");
    }
    // The list of teams is only in the main database.
    for table in ["team", "team_database", "team_person", "front_link", "front_session", "team_job", "team_log"] {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM platform.{table}"))).fetch_one(&a.pool).await.unwrap();
        assert_eq!(n, 0, "{table}");
    }
    // One team cannot take all connections or hold a question open forever.
    let limits: Vec<(i32,)> = sqlx::query_as("SELECT rolconnlimit FROM pg_roles WHERE rolname = $1").bind(&of_a).fetch_all(&s.main.pool).await.unwrap();
    assert_eq!(limits, [(20,)]);
    let mut many = Vec::new();
    for _ in 0..25 {
        many.push(PgConnection::connect_with(&as_a).await);
    }
    assert!(many.iter().any(|c| c.as_ref().is_err_and(|e| e.to_string().contains("too many connections for role"))));
    assert!(sqlx::query("SELECT 1").execute(&b.pool).await.is_ok());
    drop(many);
    let (timeout,): (String,) = sqlx::query_as("SHOW statement_timeout").fetch_one(&a.pool).await.unwrap();
    assert_eq!(timeout, "25s");
    s.end().await;
}

/// A sealed value that is copied from one database to another opens nowhere.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sealed_secret_opens_only_for_its_own_team(pool: PgPool) {
    let s = Server::new(pool).await;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let whole = s.main.directory.clone().unwrap();
    let files = |team: Uuid| {
        let (files_of, parts) = (s.main.files.clone(), team.to_string());
        // As `Teams` makes them, which is tried in the other tests.
        let Files::Folder(folder) = files_of else { unreachable!() };
        std::fs::create_dir_all(folder.join("x")).unwrap();
        Files::Folder(folder.join("of").join(parts))
    };
    let (dir_a, dir_b) = (whole.of_team(a), whole.of_team(b));
    let (files_a, files_b) = (files(a), files(b));
    for (d, f) in [(&dir_a, &files_a), (&dir_b, &files_b)] {
        assert!(d.answer(f, Question::Ready).await.trouble.is_none());
    }
    let provider = Uuid::now_v7();
    let sealed = directory::seal(&files_a, Some(a), provider, "a secret").await.unwrap().unwrap();
    let check =
        |secret: String| Question::Check { provider, kind: "openid".into(), issuer: "http://127.0.0.1:9".into(), client_id: "x".into(), secret: Some(secret) };
    // Each has a key of its own, and even with the same key the name of the team would not fit.
    let key = |t: Uuid| match &s.main.files {
        Files::Folder(f) => std::fs::read_to_string(f.join("secrets/teams").join(t.to_string()).join("key")).unwrap(),
        _ => unreachable!(),
    };
    assert_ne!(key(a), key(b));
    let its = harbor::sealed::Key::from_text(&key(a)).unwrap();
    assert_eq!(its.open(&format!("team/{a}/provider/{provider}/client_secret"), &sealed).unwrap(), b"a secret");
    for what in [format!("team/{b}/provider/{provider}/client_secret"), format!("provider/{provider}/client_secret")] {
        assert!(its.open(&what, &sealed).is_none(), "{what}");
    }
    assert!(dir_b.answer(&files_b, check(sealed)).await.trouble.is_some());
    s.end().await;
}

/// Two changes, of which the second breaks in the middle for one team of three.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_that_breaks_leaves_every_team_whole(pool: PgPool) {
    let s = Server::new(pool).await;
    for (address, owner) in [("tidewater", "ada@example.com"), ("saltmarsh", "ben@example.com"), ("northwind", "cleo@example.com")] {
        s.team(address, owner).await;
    }
    bring(&s.app("saltmarsh").await, "Birchwood").await;
    // What stands in one of them that nobody thought of.
    let odd = owner_of(&s, "saltmarsh").await;
    sqlx::query("CREATE TABLE platform.in_the_way (id int)").execute(&odd).await.unwrap();

    let changes = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations")).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, changes.path().join(path.file_name().unwrap())).unwrap();
    }
    std::fs::write(changes.path().join("9998_first.sql"), "ALTER TABLE platform.club ADD COLUMN nickname text;").unwrap();
    std::fs::write(
        changes.path().join("9999_second.sql"),
        "ALTER TABLE platform.club ADD COLUMN motto text; UPDATE people.person SET first_name = 'Changed'; CREATE TABLE platform.in_the_way (id int);",
    )
    .unwrap();
    let next = Migrator::new(changes.path()).await.unwrap();
    let error = s.teams.update_all(&next, None, true).await.unwrap_err().to_string();
    assert!(error.contains("saltmarsh") && error.contains("release stops"), "{error}");

    let has = async |address: &str, column: &str| {
        let pool = owner_of(&s, address).await;
        let (n,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM information_schema.columns WHERE table_schema = 'platform' AND table_name = 'club' AND column_name = $1")
                .bind(column)
                .fetch_one(&pool)
                .await
                .unwrap();
        pool.close().await;
        n == 1
    };
    // In the order they were made: done, stopped, not begun.
    assert!(has("tidewater", "motto").await);
    assert!(has("saltmarsh", "nickname").await && !has("saltmarsh", "motto").await);
    assert!(!has("northwind", "nickname").await);
    let (changed,): (i64,) = sqlx::query_as("SELECT count(*) FROM people.person WHERE first_name = 'Changed'").fetch_one(&odd).await.unwrap();
    assert_eq!(changed, 0);
    // The program that runs works with all three, whatever they have by now.
    for address in ["tidewater", "saltmarsh", "northwind"] {
        assert!(sqlx::query("SELECT 1 FROM people.person LIMIT 1").execute(&s.app(address).await.pool).await.is_ok(), "{address}");
    }
    // The keeper does not try a failed one again by itself, and the list says what is wrong.
    s.teams.keep().await.unwrap();
    let Told::Teams { teams, .. } = s.teams.operate(Ask::List).await.unwrap() else { panic!() };
    let problems: Vec<_> = teams.iter().filter(|t| t.problem.is_some()).map(|t| t.address.as_str()).collect();
    assert_eq!(problems, ["saltmarsh"]);

    // What was in the way is gone, and the next release goes through.
    sqlx::query("DROP TABLE platform.in_the_way").execute(&odd).await.unwrap();
    odd.close().await;
    // It stops when its time is up, and goes on where it was.
    assert!(!s.teams.update_all(&next, Some(std::time::Instant::now() - Duration::from_secs(1)), true).await.unwrap());
    assert!(s.teams.update_all(&next, None, true).await.unwrap());
    for address in ["tidewater", "saltmarsh", "northwind"] {
        assert!(has(address, "motto").await, "{address}");
    }

    // A change may come later than one with a higher number. No team is passed over.
    std::fs::write(changes.path().join("9000_between.sql"), "ALTER TABLE platform.club ADD COLUMN slogan text;").unwrap();
    let late = Migrator::new(changes.path()).await.unwrap();
    assert!(s.teams.update_all(&late, None, true).await.unwrap());
    for address in ["tidewater", "saltmarsh", "northwind"] {
        assert!(has(address, "slogan").await, "{address}");
    }

    // A team with an older database than the program needs is not served by half: it gets a clear page.
    sqlx::query("UPDATE platform.team_database SET version = 1, problem = 'x' WHERE name = (SELECT database FROM platform.team WHERE address = 'saltmarsh')")
        .execute(&s.main.pool)
        .await
        .unwrap();
    let mut v = s.visitor();
    let r = v.at("saltmarsh").get("/v1/session").await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (503, &json!("updating")));
    assert_eq!(v.at("tidewater").get("/v1/session").await.status, 401);
    s.end().await;
}

async fn owner_of(s: &Server, address: &str) -> PgPool {
    let (name,): (String,) = sqlx::query_as("SELECT database FROM platform.team WHERE address = $1").bind(address).fetch_one(&s.main.pool).await.unwrap();
    PgPoolOptions::new().max_connections(1).connect_with(s.main.pool.connect_options().as_ref().clone().database(&name)).await.unwrap()
}

/// Changes may come out of order, and a team that is updated ends with the database a new team gets.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_updated_team_has_the_database_of_a_new_one(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    s.team("saltmarsh", "ben@example.com").await;
    let names = [name_of(&s, "tidewater").await, name_of(&s, "saltmarsh").await];
    let older = owner_of(&s, "tidewater").await;
    shape::empty(&older).await;
    shape::begin_before(&older).await;
    shape::grant(&older, &names[0]).await;
    // Nothing but a card that was stolen, and the charge that said so.
    sqlx::raw_sql(
        "BEGIN; SET LOCAL session_replication_role = replica;
         INSERT INTO billing.account (id, person_id, club_id, currency) VALUES (gen_random_uuid(), gen_random_uuid(), gen_random_uuid(), 'USD');
         INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind) SELECT gen_random_uuid(), id, 'demo', 'tok_stolen', 'card' FROM billing.account;
         INSERT INTO billing.payment (id, club_id, account_id, method_id, how, amount_minor, currency, state, cause, provider, decline_code, actor, settled_at)
           SELECT gen_random_uuid(), a.club_id, a.id, m.id, 'card', 12900, 'USD', 'declined', 'run', 'demo', '5 raw:41', '{\"kind\": \"harbor\"}', now() FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id;
         INSERT INTO billing.provider_account (id, club_id, provider, key_name) VALUES (gen_random_uuid(), gen_random_uuid(), 'adyen', 'cards'), (gen_random_uuid(), gen_random_uuid(), 'demo', 'demo');
         COMMIT;",
    )
    .execute(&older)
    .await
    .unwrap();
    older.close().await;
    sqlx::query("UPDATE platform.team_database SET version = $2 WHERE name = $1")
        .bind(&names[0])
        .bind(shape::BEFORE.len() as i64)
        .execute(&s.main.pool)
        .await
        .unwrap();
    assert_eq!(s.visitor().at("tidewater").get("/v1/session").await.status, 503);

    assert!(s.teams.update_all(&db::MIGRATIONS, None, true).await.unwrap());
    let mut shapes = vec![];
    for (address, name) in ["tidewater", "saltmarsh"].iter().zip(&names) {
        let pool = owner_of(&s, address).await;
        let kept: Vec<(String, Option<String>)> =
            sqlx::query_as("SELECT f.next, m.finished FROM billing.payment_failure f JOIN billing.payment_method m ON m.id = f.method_id")
                .fetch_all(&pool)
                .await
                .unwrap();
        let on: Vec<String> = sqlx::query_scalar("SELECT provider FROM billing.provider_account WHERE state = 'on'").fetch_all(&pool).await.unwrap();
        assert_eq!(on, if *address == "tidewater" { vec!["demo"] } else { vec![] }, "{address}");
        takes_no_provider(&pool).await;
        let stolen = ("another".to_string(), Some("another".to_string()));
        assert_eq!(kept, if *address == "tidewater" { vec![stolen] } else { vec![] }, "{address}");
        // Each has a user of its own, named like its database.
        let own = |(k, v): (String, String)| (k.replace(name.as_str(), "the team"), v.replace(name.as_str(), "the team"));
        shapes.push(shape::shape(&pool).await.into_iter().map(own).collect::<shape::Shape>());
        pool.close().await;
    }
    assert!(shapes[0].keys().any(|k| k.ends_with(" of the team")));
    let found = shape::differ(&shapes[1], &shapes[0]);
    assert_eq!(s.visitor().at("tidewater").get("/v1/session").await.status, 401);
    s.end().await;
    assert!(found.is_empty(), "{} things are not the same:\n{}", found.len(), found.join("\n"));
}

/// A server whose directory is somewhere else, as on AWS. The test answers for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_that_has_to_wait_is_carried_on_and_never_left_half_made(pool: PgPool) {
    let mut main = common::app(pool);
    main.directory = None;
    main.work = Work::Queue;
    main.sign_in = Arc::default();
    let s = Server::of(main).await;
    let mut v = s.visitor();
    v.prove("ada@example.com").await;
    let made = v.post("/v1/hosting/teams", json!({ "name": "Tidewater", "country": "NL", "address": "tidewater", "your_name": "Ada", "agreed": true })).await;
    assert_eq!((made.status.as_u16(), &made.body["state"]), (201, &json!("making")));
    let id = made.body["id"].as_str().unwrap().to_string();
    let path = format!("/v1/hosting/teams/{id}");
    // Still being made, and it says so.
    assert_eq!(v.post(&format!("{path}/enter"), json!({})).await.status, 503);
    assert_eq!(v.at("tidewater").get("/v1/session").await.body["type"], "making");
    // Somebody else cannot have the address meanwhile.
    let mut ben = s.visitor();
    ben.prove("ben@example.com").await;
    assert_eq!(ben.get("/v1/hosting/addresses/tidewater").await.status, 422);

    // AWS says it is too busy.
    let answer = async |answer: Answer| {
        let Files::Folder(folder) = &s.main.files else { unreachable!() };
        let asked = folder.join("directory/requests").join(&id);
        let file = common::whole(&asked).remove(0);
        let question: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        std::fs::remove_file(&file).unwrap();
        let to = folder.join("directory/answers").join(&id);
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join(file.file_name().unwrap()), serde_json::to_vec(&answer).unwrap()).unwrap();
        question
    };
    let busy = Trouble { kind: TroubleKind::Unreachable, text: "AWS is busy.".into(), after: None };
    let question = answer(Answer { trouble: Some(busy), ..Answer::default() }).await;
    assert_eq!((&question["ask"], &question["origin"]), (&json!("open"), &json!("https://tidewater.app.example.com")));
    assert_eq!(v.at(BASE).get(&path).await.body["state"], "making");
    // Asked again at once it waits its time, and then the keeper asks once more without anybody looking.
    s.teams.keep().await.unwrap();
    let (asked, problem): (Option<Uuid>, Option<String>) = sqlx::query_as("SELECT asked, problem FROM platform.team").fetch_one(&s.main.pool).await.unwrap();
    assert_eq!((asked, problem.as_deref()), (None, Some("AWS is busy.")));
    sqlx::query("UPDATE platform.team SET try_after = now(), created_at = now() - interval '5 minutes'").execute(&s.main.pool).await.unwrap();
    s.teams.keep().await.unwrap();
    let page = PasswordPage {
        authorize_url: "https://x.example.com/oauth2/authorize".into(),
        sign_out_url: "https://x.example.com/logout".into(),
        add_passkey_url: "https://x.example.com/passkeys/add".into(),
        client_id: "c".into(),
    };
    answer(Answer { page: Some(page), ..Answer::default() }).await;
    s.teams.keep().await.unwrap();
    assert_eq!(v.get(&path).await.body["state"], "open");
    // Its owner was not looking any more, so there is an email.
    assert!(mails(&s.main.files, "ada@example.com").await.last().unwrap().contains("Tidewater is ready"));
    // The owner has an account asked for, and goes in by the link meanwhile.
    let question = answer(Answer::default()).await;
    assert_eq!((&question["ask"], &question["act"], &question["username"]), (&json!("account"), &json!("invite"), &json!("ada@example.com")));
    v.go_in(&id).await;
    assert_eq!(v.get("/v1/session").await.body["email"], "ada@example.com");
    // People come back only to the address of the team.
    let begin = |address: &str| json!({ "purpose": "sign_in", "way": "password", "address": address });
    assert_eq!(v.post("/v1/session/begin", begin("https://saltmarsh.app.example.com")).await.status, 422);
    let trip = v.post("/v1/session/begin", begin("https://tidewater.app.example.com")).await;
    assert!(trip.body["url"].as_str().unwrap().starts_with("https://x.example.com/oauth2/authorize?"), "{}", trip.body);
    s.end().await;
}

/// The function that speaks to directories knows the team only from the place of the question.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_is_answered_where_it_was_asked(pool: PgPool) {
    let app = common::app(pool);
    let Files::Folder(folder) = &app.files else { unreachable!() };
    let it = Directory::new(Keep::Folder(folder.join("secrets")), Accounts::None, None, true).unwrap();
    let (team, id) = (Uuid::now_v7(), Uuid::now_v7());
    let key = format!("directory/requests/{team}/{id}.json");
    app.files.put(&key, serde_json::to_vec(&Question::Open { origin: "https://a.app.example.com".into(), name: "A".into() }).unwrap()).await.unwrap();
    it.act_on_file(&app.files, &key).await.unwrap();
    assert!(app.files.get(&format!("directory/answers/{team}/{id}.json")).await.unwrap().is_some());
    assert!(app.files.get(&format!("directory/public/{team}.json")).await.unwrap().is_some());
    assert!(app.files.get("directory/public.json").await.unwrap().is_none());
    assert!(app.files.get(&key).await.unwrap().is_none());
    for bad in ["directory/requests/x/1.json", "directory/requests/../1.json", "directory/answers/1.json"] {
        assert!(it.act_on_file(&app.files, bad).await.is_err(), "{bad}");
    }
}

/// The same for the function that reads other systems, and it is the only one that can open their passwords.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_password_for_another_system_opens_only_for_its_own_team(pool: PgPool) {
    let app = common::app(pool);
    let Files::Folder(folder) = &app.files else { unreachable!() };
    let it = Outside::new(Keep::Folder(folder.join("secrets/connections")), folder.join("reading/work"), false);
    let (a, b, id, connection) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let ask = async |team: Uuid, question: Value| {
        let key = format!("reading/requests/{team}/{id}.json");
        app.files.put(&key, question.to_string().into_bytes()).await.unwrap();
        it.act_on_file(&app.files, &key, Duration::from_secs(30)).await.unwrap();
        assert!(app.files.get(&key).await.unwrap().is_none());
        let answer = app.files.get(&format!("reading/answers/{team}/{id}.json")).await.unwrap().unwrap();
        serde_json::from_slice::<outside::Answer>(&answer).unwrap()
    };
    let its = |team: Uuid| Files::Within {
        files: Box::new(app.files.clone()),
        place: team.to_string(),
        kinds: &["reading/requests", "reading/answers", "reading/public", "incoming"],
    };
    for team in [a, b] {
        assert!(ask(team, json!({ "ask": "ready" })).await.trouble.is_none());
    }
    assert!(app.files.get("reading/public.json").await.unwrap().is_none());
    let typed = Uuid::new_v4().to_string();
    let sealed = outside::seal(&its(a), Some(a), connection, &typed).await.unwrap().unwrap();
    let kept = |team: Uuid| folder.join("secrets/connections/teams").join(team.to_string());
    let key = harbor::sealed::Key::from_text(&std::fs::read_to_string(kept(a).join("key")).unwrap()).unwrap();
    assert_eq!(key.open(&format!("team/{a}/connection/{connection}/password"), &sealed).unwrap(), typed.as_bytes());
    for what in [format!("team/{b}/connection/{connection}/password"), format!("connection/{connection}/password")] {
        assert!(key.open(&what, &sealed).is_none(), "{what}");
    }
    // Sent on by the other team, with the same id of a connection.
    let look = json!({
        "ask": "look", "connection": connection, "password": sealed, "source": "desk", "time_zone": "UTC", "recipe": null,
        "place": { "engine": "postgres", "host": "db.example.com", "port": 5432, "database": "desk", "user": "reader", "certificates": null }
    });
    assert_eq!(ask(b, look).await.trouble.unwrap().text, "What you typed could not be read. Type it again.");

    // Throwing one team away leaves the other.
    std::fs::write(kept(a).join(connection.to_string()), "{}").unwrap();
    assert!(ask(a, json!({ "ask": "close" })).await.trouble.is_none());
    assert!(!kept(a).exists() && kept(b).join("key").exists());
    for bad in ["reading/requests/x/1.json", "reading/requests/../1.json", "reading/answers/1.json"] {
        assert!(it.act_on_file(&app.files, bad, Duration::from_secs(30)).await.is_err(), "{bad}");
    }
}

/// What the reader leaves is found without looking through a folder, and one team's lost or stuck import holds up no other.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_import_is_taken_up_in_its_own_team(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    s.team("saltmarsh", "ben@example.com").await;
    let apps = [s.app("tidewater").await, s.app("saltmarsh").await];
    let names = ["Alderton", "Birchwood"];
    for (app, last_name) in apps.iter().zip(names) {
        let feed = Uuid::now_v7();
        sqlx::query("INSERT INTO platform.feed (id, source, every_minutes) VALUES ($1, 'old', 60)").bind(feed).execute(&app.pool).await.unwrap();
        let mut brought = Vec::new();
        let people = format!("id,first_name,last_name,birth_date\nP1,Cleo,{last_name},1990-05-06\n");
        for (file, bytes) in folder(&[("people", &people)]).into_iter().chain([("ready.json".to_string(), b"{}".to_vec())]) {
            let key = format!("incoming/old/1/{file}");
            app.files.put(&key, bytes).await.unwrap();
            brought.push(key);
        }
        sqlx::query("INSERT INTO platform.connection (id, feed_id, engine, host, port, database_name, user_name, brought) VALUES ($1, $2, 'postgres', 'db.example.com', 5432, 'desk', 'reader', $3)")
            .bind(Uuid::now_v7())
            .bind(feed)
            .bind(&brought)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let import =
        async |app: &App| sqlx::query_as::<_, (Uuid, String, i16)>("SELECT id, state, taken_up FROM platform.import_batch").fetch_one(&app.pool).await.unwrap();
    let left = async |app: &App| {
        let told: i32 = sqlx::query_scalar("SELECT cardinality(brought) FROM platform.connection").fetch_one(&app.pool).await.unwrap();
        (told, app.files.list("incoming/old").await.unwrap().len())
    };
    // A switch that was lost at both as well, and somebody is at the first one.
    let turn = Uuid::now_v7();
    for app in &apps {
        sqlx::raw_sql("INSERT INTO platform.move (id, name, size, switch_on, billing_day) VALUES (gen_random_uuid(), 'Tidewater', 'small', current_date, 1);")
            .execute(&app.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO platform.move_turn (id, move_id, what, name, started_by, begun_at) SELECT $1, id, 'club', name, '{}', now() - interval '6 minutes' FROM platform.move")
            .bind(turn)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let mut switching = apps[0].pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock($1)").bind(db::lock_key(&format!("turn {turn}"))).execute(&mut *switching).await.unwrap();
    // Nobody does the jobs that are started here, so both checks are lost.
    s.teams.tidy_all().await.unwrap();
    for (app, tries) in apps.iter().zip([0i16, 1]) {
        assert_eq!(sqlx::query_scalar::<_, i16>("SELECT taken_up FROM platform.move_turn").fetch_one(&app.pool).await.unwrap(), tries);
    }
    sqlx::query("SELECT pg_advisory_unlock_all()").execute(&mut *switching).await.unwrap();
    drop(switching);
    let stand_still = async || {
        for app in &apps {
            sqlx::query("UPDATE platform.import_batch SET updated_at = now() - interval '21 minutes'").execute(&app.pool).await.unwrap();
        }
        s.teams.tidy_all().await.unwrap();
    };
    let (first, second) = (import(&apps[0]).await.0, import(&apps[1]).await.0);
    let mut at_it = apps[0].pool.acquire().await.unwrap();
    let key = db::lock_key(&format!("check import {first}"));
    sqlx::query("SELECT pg_advisory_lock($1)").bind(key).execute(&mut *at_it).await.unwrap();
    stand_still().await;
    assert_eq!(import(&apps[0]).await, (first, "checking".into(), 0), "somebody is at it");
    assert_eq!(import(&apps[1]).await, (second, "checking".into(), 1));
    assert!(left(&apps[0]).await.0 > 0 && left(&apps[1]).await.1 > 0, "nothing goes that nobody checked");

    apps[1].run(Job::Check(second), None).await.unwrap();
    apps[1].run(Job::Load(second), None).await.unwrap();
    s.teams.tidy_all().await.unwrap();
    assert_eq!((import(&apps[1]).await.1.as_str(), left(&apps[1]).await), ("done", (0, 0)));

    sqlx::query("SELECT pg_advisory_unlock($1)").bind(key).execute(&mut *at_it).await.unwrap();
    drop(at_it);
    for _ in 0..3 {
        stand_still().await;
    }
    assert_eq!(import(&apps[0]).await.1, "failed");
    assert_eq!(import(&apps[1]).await.1, "done");
    let people = async |app: &App| sqlx::query_scalar::<_, String>("SELECT last_name FROM people.person").fetch_all(&app.pool).await.unwrap();
    assert_eq!((people(&apps[0]).await.len(), people(&apps[1]).await), (0, vec!["Birchwood".to_string()]));
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_has_so_many_jobs_at_once_and_the_others_wait(pool: PgPool) {
    let mut main = common::app(pool);
    main.work = Work::Queue;
    let s = Server::of(main).await;
    // The directory answers in the background here, so the page asks until the team is open.
    let mut ids = Vec::new();
    for (address, owner) in [("tidewater", "ada@example.com"), ("saltmarsh", "ben@example.com")] {
        let mut v = s.visitor();
        v.prove(owner).await;
        let r = v.post("/v1/hosting/teams", json!({ "name": "T", "country": "NL", "address": address, "your_name": "A", "agreed": true })).await;
        let id = r.body["id"].as_str().unwrap().to_string();
        for _ in 0..200 {
            if v.get(&format!("/v1/hosting/teams/{id}")).await.body["state"] == "open" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        ids.push(id.parse::<Uuid>().unwrap());
    }
    let (a, b) = (ids[0], ids[1]);
    let job = |team: Uuid| format!("jobs/{team}/{}.json", Uuid::now_v7());
    // Two are running somewhere else.
    for _ in 0..2 {
        sqlx::query("INSERT INTO platform.team_job (key, team_id, state, until) VALUES ($1, $2, 'running', now() + interval '10 minutes')")
            .bind(job(a))
            .bind(a)
            .execute(&s.main.pool)
            .await
            .unwrap();
    }
    let (of_a, of_b) = (job(a), job(b));
    for key in [&of_a, &of_b] {
        s.main.files.put(key, serde_json::to_vec(&Job::Tidy).unwrap()).await.unwrap();
        s.teams.work(key, None).await.unwrap();
    }
    assert!(s.main.files.get(&of_a).await.unwrap().is_some(), "waits its turn");
    assert!(s.main.files.get(&of_b).await.unwrap().is_none(), "the other team is not held up");
    // One of the two was cut off long ago. That makes room.
    sqlx::query(
        "UPDATE platform.team_job SET until = now() - interval '1 minute' WHERE key = (SELECT min(key) FROM platform.team_job WHERE state = 'running')",
    )
    .execute(&s.main.pool)
    .await
    .unwrap();
    s.teams.work(&of_a, None).await.unwrap();
    assert!(s.main.files.get(&of_a).await.unwrap().is_none());
    // A second notice of a job that runs does not run it again.
    let twice = job(b);
    s.main.files.put(&twice, serde_json::to_vec(&Job::Tidy).unwrap()).await.unwrap();
    sqlx::query("INSERT INTO platform.team_job (key, team_id, state, until) VALUES ($1, $2, 'running', now() + interval '10 minutes')")
        .bind(&twice)
        .bind(b)
        .execute(&s.main.pool)
        .await
        .unwrap();
    s.teams.work(&twice, None).await.unwrap();
    assert!(s.main.files.get(&twice).await.unwrap().is_some());
    // A job of nobody, or of a team that is closed, is thrown away.
    s.teams.operate(Ask::Close { team: "saltmarsh".into(), by: "Test".into() }).await.unwrap();
    for key in [job(b), job(Uuid::now_v7()), format!("jobs/{}.json", Uuid::now_v7())] {
        s.main.files.put(&key, serde_json::to_vec(&Job::Tidy).unwrap()).await.unwrap();
        s.teams.work(&key, None).await.unwrap();
        assert!(s.main.files.get(&key).await.unwrap().is_none(), "{key}");
    }
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn support_comes_in_only_when_let_in_and_can_change_nothing(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    s.team("saltmarsh", "ben@example.com").await;
    let ask = |team: &str| Ask::Help { team: team.into(), by: "Robin".into() };
    assert!(s.teams.operate(ask("tidewater")).await.is_err());
    assert_eq!(a.at("tidewater").post("/v1/help", json!({ "hours": 200 })).await.status, 422);
    let r = a.post("/v1/help", json!({ "hours": 2 })).await;
    assert_eq!((r.status.as_u16(), &r.body["by"]), (200, &json!("Ada Moss")));
    assert!(s.teams.operate(ask("saltmarsh")).await.is_err(), "only the team that said yes");

    let Told::Link { url, .. } = s.teams.operate(ask("tidewater")).await.unwrap() else { panic!() };
    let token = url.strip_prefix("https://tidewater.app.example.com/sign-in#").unwrap();
    let mut robin = s.visitor();
    assert_eq!(robin.at("tidewater").post("/v1/session", json!({ "token": token })).await.status, 204);
    assert_eq!(robin.get("/v1/people").await.status, 200);
    // Every change there is, and everything about who comes in, is refused.
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    // What was refused is written down in the team's own log, and nothing else is.
    let kept = async || {
        let pool = s.app("tidewater").await.pool.clone();
        let mut counts = everything(&pool).await;
        counts.retain(|(table, _)| !["platform.audit_log", "platform.refusal"].contains(&table.as_str()));
        let lines: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action <> 'access.refused'").fetch_one(&pool).await.unwrap();
        (counts, lines)
    };
    let before = kept().await;
    robin.extra = vec![("if-match".into(), "\"1\"".into())];
    for (name, asks, body) in routes::all() {
        if asks == Nothing || ["signOut", "endSession", "lockSession"].contains(&name) {
            continue;
        }
        let found = spec["paths"]
            .as_object()
            .unwrap()
            .iter()
            .flat_map(|(p, m)| m.as_object().unwrap().iter().map(move |(m, o)| (p, m, o)))
            .find(|x| x.2["operationId"] == name)
            .unwrap();
        let path = found.0.replace("{id}", NOBODY).replace("{rule}", NOBODY).replace("{other}", NOBODY).replace("{width}", "320");
        if found.1 != "get" {
            let r = robin.send(&found.1.to_uppercase(), &path, Some(body)).await;
            assert!(r.status.is_client_error(), "{name}: {} {}", r.status, r.body);
        } else if ["/v1/staff", "/v1/roles", "/v1/keys", "/v1/sign-in", "/v1/help", "/v1/exports", "/v1/imports"].iter().any(|a| path.starts_with(a)) {
            assert_eq!(robin.get(&path).await.status, 403, "{name}");
        }
    }
    assert_eq!(kept().await, before);

    // It is in the activity, and among the staff there is nobody to give a role to.
    let allowed = a.get("/v1/audit-log?what=access%20give").await.body.to_string();
    let used = a.get("/v1/audit-log?what=signin").await.body.to_string();
    assert!(allowed.contains("help.allowed"), "{allowed}");
    assert!(used.contains("help.used") && used.contains("Robin"), "{used}");
    assert!(!a.get("/v1/staff").await.body.to_string().contains("Harbor support"));
    let (support,): (Uuid,) = sqlx::query_as("SELECT id FROM platform.staff_user WHERE support").fetch_one(&s.app("tidewater").await.pool).await.unwrap();
    a.extra = vec![("if-match".into(), "\"1\"".into())];
    assert_eq!(a.send("PATCH", &format!("/v1/staff/{support}"), Some(json!({ "name": "X" }))).await.status, 404);
    a.extra.clear();

    // Out at once when it is ended, and by itself when the time is up.
    assert_eq!(a.send("DELETE", "/v1/help", None).await.status, 200);
    assert_eq!(robin.get("/v1/people").await.status, 401);
    a.post("/v1/help", json!({ "hours": 1 })).await;
    let Told::Link { url, .. } = s.teams.operate(ask("tidewater")).await.unwrap() else { panic!() };
    assert_eq!(robin.post("/v1/session", json!({ "token": url.split_once('#').unwrap().1 })).await.status, 204);
    assert_eq!(robin.get("/v1/people").await.status, 200);
    let pool = s.app("tidewater").await.pool;
    sqlx::query("UPDATE platform.help_grant SET created_at = created_at - interval '2 hours', until = until - interval '2 hours'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(robin.get("/v1/people").await.status, 403);
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_closed_team_is_closed_and_can_be_opened_again(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let close = |by: &str| Ask::Close { team: "tidewater".into(), by: by.into() };
    assert!(s.teams.operate(close(" ")).await.is_err());
    s.teams.operate(close("Robin")).await.unwrap();
    let r = a.at("tidewater").get("/v1/session").await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (410, &json!("closed")));
    assert_eq!(a.at(BASE).get("/v1/hosting/session").await.body["teams"][0]["state"], "closed");
    let mut ben = s.visitor();
    ben.prove("ben@example.com").await;
    assert_eq!(ben.get("/v1/hosting/addresses/tidewater").await.status, 422, "nobody takes over the address of a closed team");
    let Told::Teams { teams, newest } = s.teams.operate(Ask::List).await.unwrap() else { panic!() };
    assert_eq!((teams[0].state.as_str(), teams[0].version), ("closed", Some(newest)));
    assert!(teams[0].bytes.unwrap() > 1_000_000 && teams[0].last_used_at.is_some());
    s.teams.operate(Ask::Open { team: "tidewater".into(), by: "Robin".into() }).await.unwrap();
    assert_eq!(a.at("tidewater").get("/v1/session").await.status, 200);
    let log: Vec<(String, String)> = sqlx::query_as("SELECT by, did FROM platform.team_log ORDER BY id").fetch_all(&s.main.pool).await.unwrap();
    assert_eq!(log, [("Robin".into(), "closed".into()), ("Robin".into(), "open".into())]);
    s.end().await;
}

/// Many people come at once, more than there are databases ready.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_at_once_get_one_team_each(pool: PgPool) {
    let s = Server::new(pool).await;
    let all = join_all((0..6).map(|n| {
        let mut v = s.visitor();
        v.from = format!("192.0.2.{n}");
        async move {
            v.prove(&format!("n{n}@example.com")).await;
            // Two of them want the same address.
            let address = ["alpine", "birch", "cedar", "dune", "ember", "alpine"][n];
            v.post("/v1/hosting/teams", json!({ "name": "T", "country": "NL", "address": address, "your_name": "A", "agreed": true })).await
        }
    }))
    .await;
    assert_eq!(all.iter().filter(|r| r.status == 201).count(), 5);
    for _ in 0..3 {
        s.teams.keep().await.unwrap();
    }
    let teams: Vec<(String, String)> = sqlx::query_as("SELECT state, database FROM platform.team ORDER BY database").fetch_all(&s.main.pool).await.unwrap();
    assert!(teams.len() == 5 && teams.iter().all(|t| t.0 == "open"), "{teams:?}");
    assert!(teams.windows(2).all(|w| w[0].1 != w[1].1), "{teams:?}");
    // One person cannot make them without end.
    let mut v = s.visitor();
    v.prove("greedy@example.com").await;
    let mut made = 0;
    for address in ["one-a", "one-b", "one-c", "one-d", "one-e", "one-f"] {
        made += i32::from(
            v.post("/v1/hosting/teams", json!({ "name": "T", "country": "NL", "address": address, "your_name": "A", "agreed": true })).await.status == 201,
        );
    }
    assert_eq!(made, 5);
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_install_for_one_team_has_none_of_it(pool: PgPool) {
    let app = common::app(pool);
    let client = Client::new(&app).with("x-harbor-request", "1");
    for (method, path) in [("POST", "/v1/hosting/links"), ("GET", "/v1/hosting/session"), ("POST", "/v1/hosting/teams")] {
        assert_eq!(client.send(method, path, Some(json!({}))).await.status, 404, "{method} {path}");
    }
    assert!(client.get("/v1/session/options").await.body["team"].is_null());
    let admin = common::with_key(&app, &["settings.manage"]).await;
    assert_eq!(admin.get("/v1/help").await.status, 404);
    db::migrate(&app.pool).await.unwrap();
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM platform.team_database").fetch_one(&app.pool).await.unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_payment_provider_can_be_switched_on_for_a_team(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let club = json!({ "name": "Tidewater North", "time_zone": "Europe/Amsterdam", "currency": "EUR", "country": "NL" });
    let club = a.at("tidewater").post("/v1/clubs", club).await;
    assert_eq!(club.status, 201, "{}", club.body);
    let billing = format!("/v1/clubs/{}/billing", club.body["id"].as_str().unwrap());
    for provider in ["stripe", "demo"] {
        a.extra = vec![("idempotency-key".into(), format!("try-{provider}")), ("if-match".into(), "\"1\"".into())];
        let r = a.post(&billing, json!({ "provider": { "provider": provider, "key_name": "", "settings": {}, "on": true } })).await;
        assert_eq!(r.status, 403, "{}", r.body);
    }
    a.extra.clear();
    let shown = a.get(&billing).await;
    assert_eq!((shown.status.as_u16(), &shown.body["provider_kinds"]), (200, &json!([])), "{}", shown.body);
    // Not even one that somebody puts in the database: nothing is asked of a provider.
    let app = s.app("tidewater").await;
    assert!(app.files.put("payments/asks/x.json", vec![]).await.is_err());
    let account = Uuid::now_v7();
    let mut b = s.team("lakeside", "ben@example.com").await;
    past_the_database(&s, "tidewater").await;
    sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, name, kinds, key_name, settings, state) VALUES ($1, $2::text::uuid, 'adyen', 'Cards', '{card}', 'tidewater', '{\"merchant_account\":\"TidewaterCards\"}', 'on')")
        .bind(account)
        .bind(club.body["id"].as_str().unwrap())
        .execute(&app.pool)
        .await
        .unwrap();
    // A notice is refused before anything is looked up, at the team it names and at the other one alike.
    let other = s.app("lakeside").await;
    let before = (everything(&app.pool).await, everything(&other.pool).await);
    let mut said = Vec::new();
    for (host, id) in [("tidewater", account.to_string()), ("lakeside", account.to_string()), ("lakeside", NOBODY.to_string())] {
        let v = if host == "tidewater" { &mut a } else { &mut b };
        let r = v.at(host).post(&format!("/v1/payments/notices/{id}"), json!({ "notificationItems": [] })).await;
        assert_eq!(r.status, 403, "{}", r.body);
        said.push(r.body["detail"].clone());
    }
    assert!(said.iter().all(|s| *s == said[0]) && said[0].as_str().unwrap().contains("not switched on here yet"), "{said:?}");
    assert_eq!((everything(&app.pool).await, everything(&other.pool).await), before);
    s.end().await;
}

/// A place can be billed and paid by cash. No card is stored or charged, because a team has no provider.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_bills_a_place_and_charges_no_card_for_it(pool: PgPool) {
    async fn did(a: &mut Visitor, method: &str, path: &str, version: Option<&Value>, body: Value) -> Reply {
        a.extra = vec![("idempotency-key".into(), Uuid::now_v7().to_string())];
        a.extra.extend(version.map(|v| ("if-match".to_string(), format!("\"{v}\""))));
        a.send(method, path, Some(body)).await
    }
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    a.at("tidewater");
    let mut made = Vec::new();
    let day = |n: u64| chrono::Utc::now().date_naive() + chrono::Days::new(n);
    for (path, body) in [
        ("/v1/clubs", json!({ "name": "Tidewater North", "time_zone": "Europe/Amsterdam", "currency": "EUR", "country": "NL" })),
        ("/v1/people", json!({ "first_name": "June", "last_name": "Harrow", "home_club_id": "CLUB" })),
        ("/v1/activity-groups", json!({ "name": "Water" })),
        ("/v1/activities", json!({ "group_id": "GROUP", "kind": "class", "name": "Learn to Sail", "minutes": 60, "capacity": 10 })),
        ("/v1/seasons", json!({ "club_id": "CLUB", "kind": "term", "name": "Winter", "starts_on": day(5), "ends_on": day(60), "state": "published" })),
        ("/v1/programs", json!({ "season_id": "SEASON", "activity_id": "ACTIVITY", "name": "Junior Sailing", "capacity": 4, "state": "published" })),
    ] {
        let mut text = body.to_string();
        for (word, n) in [("CLUB", 0), ("GROUP", 2), ("ACTIVITY", 3), ("SEASON", 4)] {
            text = text.replace(word, made.get(n).map_or("", |m: &Value| m["id"].as_str().unwrap()));
        }
        let r = did(&mut a, "POST", path, None, serde_json::from_str(&text).unwrap()).await;
        assert!(r.status.is_success(), "{path}: {} {}", r.status, r.body);
        made.push(r.body);
    }
    let (person, program) = (made[1]["id"].as_str().unwrap(), format!("/v1/programs/{}", made[5]["id"].as_str().unwrap()));
    let r = did(&mut a, "PUT", &format!("{program}/price"), Some(&made[5]["version"]), json!({ "money": "here", "amount_minor": 40_000 })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let quote = a.get(&format!("{program}/quote?person_id={person}")).await.body;
    let sale = json!({ "person_id": person, "payer_id": quote["payer_id"], "seen": quote["seen"], "agreed": true });
    let sold = did(&mut a, "POST", &format!("{program}/enrolments"), None, sale).await;
    assert_eq!((sold.status.as_u16(), &sold.body["place"]["open_minor"]), (201, &json!(40_000)), "{}", sold.body);
    let (account, bill) = (&sold.body["place"]["account_id"], &sold.body["place"]["invoice_id"]);
    let card = did(&mut a, "POST", &format!("/v1/billing/accounts/{}/methods", account.as_str().unwrap()), None, json!({ "kind": "card" })).await;
    assert!(!card.status.is_success() || card.body["url"].is_null(), "{}", card.body);
    let pay = |how: &str| json!({ "account_id": account, "amount_minor": 40_000, "how": how, "invoice_id": bill });
    let stored = did(&mut a, "POST", "/v1/payments", None, pay("stored")).await;
    assert!(!stored.status.is_success(), "{}", stored.body);
    let app = s.app("tidewater").await;
    let asked: i64 =
        sqlx::query_scalar("SELECT (SELECT count(*) FROM billing.payment) + (SELECT count(*) FROM billing.provider_ask)").fetch_one(&app.pool).await.unwrap();
    assert_eq!(asked, 0);
    let cash = did(&mut a, "POST", "/v1/payments", None, pay("cash")).await;
    assert_eq!(cash.status, 201, "{}", cash.body);
    let bill = a.get(&format!("/v1/invoices/{}", bill.as_str().unwrap())).await.body;
    assert_eq!(bill["state"], "paid", "{bill}");
    s.end().await;
}

/// The database says no by itself, also to whoever owns it.
async fn takes_no_provider(pool: &PgPool) {
    let mut tx = pool.begin().await.unwrap();
    let club = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater Pier', 'Europe/Amsterdam', 'EUR', 'NL')")
        .bind(club)
        .execute(&mut *tx)
        .await
        .unwrap();
    let add = "INSERT INTO billing.provider_account (id, club_id, provider, key_name) VALUES (gen_random_uuid(), $1, $2, 'cards')";
    sqlx::query(add).bind(club).bind("demo").execute(&mut *tx).await.unwrap();
    for (sql, provider) in [
        (add, "adyen"),
        (add, "stripe"),
        ("UPDATE billing.provider_account SET provider = $2 WHERE club_id = $1", "adyen"),
        ("UPDATE billing.provider_account SET state = 'on' WHERE $1::uuid IS NOT NULL AND provider = $2", "adyen"),
    ] {
        let mut part = tx.begin().await.unwrap();
        // Where none is there, nothing changes.
        match sqlx::query(sql).bind(club).bind(provider).execute(&mut *part).await {
            Err(e) => assert!(e.to_string().contains("no payment provider can be used by a team yet"), "{sql}: {e}"),
            Ok(done) => assert_eq!(done.rows_affected(), 0, "{sql} with {provider}"),
        }
        part.rollback().await.unwrap();
    }
    tx.rollback().await.unwrap();
}

/// New, brought back from a copy, taken back to before that, and filled with invented people.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_database_made_for_a_team_knows_that_it_is_one(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&s, "tidewater").await.0[0].id.to_string();
    let knows = async |pool: &PgPool| sqlx::query_scalar::<_, bool>("SELECT billing.is_of_a_team()").fetch_one(pool).await.unwrap();
    assert!(knows(&s.app("tidewater").await.pool).await);
    assert_eq!(put_back(&s, "tidewater", &copy).await.state, "done");
    assert!(knows(&s.app("tidewater").await.pool).await, "also one that a copy was loaded into");
    assert!(!knows(&s.main.pool).await);
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_of_a_team_takes_no_real_payment_provider(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    s.team("tidewater", "ada@example.com").await;
    let app = s.app("tidewater").await;
    takes_no_provider(&app.pool).await;
    // Its own user cannot take that away.
    for sql in ["ALTER TABLE billing.provider_account DISABLE TRIGGER closed_to_teams", "SET session_replication_role = replica"] {
        assert!(sqlx::query(sql).execute(&app.pool).await.is_err(), "{sql}");
    }

    // One that is there all the same comes back switched off.
    let club = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'Europe/Amsterdam', 'EUR', 'NL')")
        .bind(club)
        .execute(&app.pool)
        .await
        .unwrap();
    past_the_database(&s, "tidewater").await;
    let add = "INSERT INTO billing.provider_account (id, club_id, provider, key_name) VALUES (gen_random_uuid(), $1, 'adyen', 'cards')";
    sqlx::query(add).bind(club).execute(&app.pool).await.unwrap();
    let owner = owner_of(&s, "tidewater").await;
    sqlx::query("ALTER TABLE billing.provider_account ENABLE TRIGGER closed_to_teams").execute(&owner).await.unwrap();
    owner.close().await;
    s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&s, "tidewater").await.0[0].id.to_string();
    for from in [copy.as_str(), "before"] {
        let done = put_back(&s, "tidewater", from).await;
        assert_eq!((done.state.as_str(), &done.problem), ("done", &None), "{from}");
        let pool = s.app("tidewater").await.pool;
        let states: Vec<String> = sqlx::query_scalar("SELECT state FROM billing.provider_account").fetch_all(&pool).await.unwrap();
        assert_eq!(states, ["off"], "{from}");
        takes_no_provider(&pool).await;
    }

    // The invented club is billed with the pretend provider, before the team has it.
    assert_eq!(b.at("saltmarsh").post("/v1/team/invented", json!({})).await.status, 202);
    s.teams.copy_all(None).await.unwrap();
    let pool = s.app("saltmarsh").await.pool;
    let (paid, providers): (i64, Vec<String>) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM billing.payment WHERE state = 'paid'), (SELECT array_agg(DISTINCT provider) FROM billing.provider_account)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(paid > 10 && providers == ["demo"], "{paid} {providers:?}");
    takes_no_provider(&pool).await;

    // An install for one organization chooses for itself.
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'Europe/Amsterdam', 'EUR', 'NL')")
        .bind(club)
        .execute(&s.main.pool)
        .await
        .unwrap();
    sqlx::query(add).bind(club).execute(&s.main.pool).await.unwrap();
    s.end().await;
}

/// Links are built from this, also those that nobody at the team's own address asked for.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_leads_to_the_address_of_its_own_team(pool: PgPool) {
    let main = App { address: Some("https://app.example.com".into()), ..common::app(pool) };
    let s = Server::of(main).await;
    for address in ["tidewater", "lakeside"] {
        s.team(address, "ada@example.com").await;
        assert_eq!(s.app(address).await.address.as_deref(), Some(s.found(address).await.origin.as_str()));
    }
    s.end().await;
}

/// Real records of one team, asked for by the owner of another who just signed in and may do everything there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn old_payments_exceptions_and_card_readers_stay_in_their_team(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    let (of_a, of_b) = (s.app("tidewater").await, s.app("saltmarsh").await);
    bring(&of_a, "Alderton").await;
    let [club, payer, provider, old, risk, reader] = std::array::from_fn(|_| Uuid::now_v7());
    let secret = auth::secret();
    past_the_database(&s, "tidewater").await;
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'Europe/Amsterdam', 'EUR', 'NL')")
        .bind(club)
        .execute(&of_a.pool)
        .await
        .unwrap();
    for (sql, id, of) in [
        ("INSERT INTO billing.account (id, club_id, person_id, currency) SELECT $1, $2, id, 'EUR' FROM people.person", payer, club),
        (
            "INSERT INTO billing.provider_account (id, club_id, provider, name, kinds, key_name, settings, state)
             VALUES ($1, $2, 'adyen', 'Cards', '{card}', 'tidewater', '{\"merchant_account\":\"TidewaterCards\"}', 'on')",
            provider,
            club,
        ),
        (
            "INSERT INTO billing.old_payment (id, account_id, paid_on, kind, cause, result, amount_minor, provider, payment_ref)
             VALUES ($1, $2, '2030-01-02', 'card', 'recurring', 'paid', 12900, 'adyen', 'old-1')",
            old,
            payer,
        ),
        (
            "INSERT INTO billing.switch_exception (id, club_id, problem, note, accepted_by) VALUES ($1, $2, 'old_charges_unseen', 'We compare every day', '{}')",
            risk,
            club,
        ),
        (
            "INSERT INTO billing.terminal (id, club_id, provider_account_id, device, name) SELECT $1, club_id, id, 'V400m-324688179', 'Front desk' FROM billing.provider_account WHERE id = $2",
            reader,
            provider,
        ),
    ] {
        assert_eq!(sqlx::query(sql).bind(id).bind(of).execute(&of_a.pool).await.unwrap().rows_affected(), 1, "{sql}");
    }
    sqlx::query(
        "INSERT INTO billing.method_link (id, account_id, kind, secret_hash, expires_at, made_by) VALUES ($1, $2, 'card', $3, now() + interval '1 day', '{}')",
    )
    .bind(Uuid::now_v7())
    .bind(payer)
    .bind(auth::hash(&secret))
    .execute(&of_a.pool)
    .await
    .unwrap();

    let why = json!({ "reason": "Nobody is charged there any more" });
    let asks = [
        ("POST", format!("/v1/old-payments/{old}/take-on"), json!({})),
        ("POST", format!("/v1/old-payments/{old}/what-for"), json!({ "days": [], "reason": "A drink" })),
        ("POST", format!("/v1/switch-exceptions/{risk}/settle"), why),
        ("POST", format!("/v1/terminals/{reader}/payments"), json!({ "account_id": payer, "amount_minor": 500 })),
        ("POST", "/v1/method-links/read".into(), json!({ "secret": secret })),
        ("DELETE", format!("/v1/terminals/{reader}"), Value::Null),
        ("DELETE", format!("/v1/switch-exceptions/{risk}"), Value::Null),
    ];
    let lists = ["terminals", "moving/exceptions", "method-links"].map(|l| format!("/v1/clubs/{club}/{l}"));
    let before = (everything(&of_a.pool).await, everything(&of_b.pool).await);
    b.at("saltmarsh");
    // Each question has the same key at both teams, so an answer that was kept for one would show at the other.
    let key = |path: &str| vec![("idempotency-key".to_string(), path.replace('/', "-"))];
    for (method, path, body) in &asks {
        b.extra = key(path);
        let r = b.send(method, path, (!body.is_null()).then(|| body.clone())).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (404, &json!("not_found")), "{method} {path}: {}", r.body);
    }
    for path in &lists {
        let r = b.get(path).await;
        assert!(r.status == 404 || r.body == json!([]), "{path}: {}", r.body);
    }
    assert_eq!((everything(&of_a.pool).await, everything(&of_b.pool).await), before);

    // The same questions are about something real at home, so it was the wall that said no.
    a.at("tidewater");
    for path in &lists {
        let r = a.get(path).await;
        assert_eq!((r.status.as_u16(), r.body.as_array().map(Vec::len)), (200, Some(1)), "{path}: {}", r.body);
    }
    for (method, path, body) in &asks {
        a.extra = key(path);
        let r = a.send(method, path, (!body.is_null()).then(|| body.clone())).await;
        assert!(![400, 401, 404].contains(&r.status.as_u16()), "{method} {path}: {} {}", r.status, r.body);
        assert!(*method != "DELETE" || r.status == 204, "{path}: {} {}", r.status, r.body);
    }
    s.end().await;
}

/// Loads two members of a club, each on a plan of their own. Harbor's own files keep their ids, so every team that loads
/// these has the same club and the same plans.
async fn bring_members(app: &App, [club, solo, family]: [Uuid; 3], members: [(Uuid, &str); 2]) {
    let mut people = String::from("id,first_name,last_name,birth_date\n");
    let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,ends_on,commitment_ends_on,billed_through,amount,currency\n");
    let billed = day().with_day(1).unwrap().pred_opt().unwrap();
    for ((person, amount), plan) in members.iter().zip([solo, family]) {
        people += &format!("{person},Cleo,Moss,1990-05-06\n");
        memberships += &format!("{person},{plan},{club},{person},active,2025-01-07,,,{billed},{amount},USD\n");
    }
    let mut files = folder(&[
        ("clubs", &format!("id,name,time_zone,currency,country\n{club},Tidewater North,America/New_York,USD,US\n")),
        (
            "plans",
            &format!(
                "id,name,description,billing_cadence,commitment_months,notice_days,people_covered\n{solo},Solo,,monthly,,,1\n{family},Family,,monthly,,,4\n"
            ),
        ),
        ("people", &people),
        ("memberships", &memberships),
    ]);
    files.insert(MANIFEST.into(), manifest(HARBOR_SOURCE).into_bytes());
    let done = run_folder(app, &files, "members", false, &actor()).await.unwrap();
    assert!(done.failure.is_none() && done.counts.iter().all(|c| c.refused == 0), "{:?} {}", done.failure, json!(done.counts));
}

/// Every price a team has, published or not, and what its members pay.
async fn prices(pool: &PgPool) -> Vec<String> {
    let sql = "SELECT 'version ' || t::text FROM catalog.version t UNION ALL SELECT 'draft ' || t::text FROM catalog.draft t
               UNION ALL SELECT 'from import ' || t::text FROM catalog.price_from_import t UNION ALL SELECT 'line ' || t::text FROM memberships.membership_price_line t ORDER BY 1";
    sqlx::query_scalar(sql).fetch_all(pool).await.unwrap()
}

/// Asks with a session, or with a key when there is one.
async fn asked(v: &mut Visitor, key: Option<&str>, version: &Value, (method, path, body): &(&str, String, Value)) -> Reply {
    v.extra = vec![("if-match".into(), format!("\"{version}\"")), ("idempotency-key".into(), Uuid::now_v7().to_string())];
    v.extra.extend(key.map(|k| ("x-api-key".to_string(), k.to_string())));
    let reply = v.send(method, path, (!body.is_null()).then(|| body.clone())).await;
    v.extra.clear();
    reply
}

/// The draft price of a plan, as the page for new members shows it.
async fn draft_price(v: &mut Visitor, plan: Uuid) -> Value {
    let page = v.get("/v1/prices-for-new-members").await.body;
    page["prices"].as_array().unwrap().iter().find(|p| p["plan_id"] == json!(plan)).cloned().unwrap_or_default()
}

/// What a plan costs at the desk, or nothing when it has no published price.
fn price_at_the_desk(plans: &Value, plan: Uuid) -> Value {
    plans.as_array().unwrap().iter().find(|p| p["id"] == json!(plan)).unwrap()["price"]["price_minor"].clone()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn sales_and_prices_stay_in_their_team_also_when_the_ids_are_the_same(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    let (of_a, of_b) = (s.app("tidewater").await, s.app("saltmarsh").await);
    let ids: [Uuid; 3] = std::array::from_fn(|_| Uuid::now_v7());
    let [club, solo, _] = ids;
    let [one, two, three, four] = std::array::from_fn(|_| Uuid::now_v7());
    bring_members(&of_a, ids, [(one, "49.00"), (two, "90.00")]).await;
    bring_members(&of_b, ids, [(three, "61.00"), (four, "99.00")]).await;
    let all: Vec<String> = auth::PERMISSIONS.iter().filter(|p| !auth::NEVER_FOR_A_KEY.contains(p)).map(|p| p.to_string()).collect();
    let key_a = auth::create_key(&of_a.pool, "everything", &all).await.unwrap();
    let key_b = auth::create_key(&of_b.pool, "everything", &all).await.unwrap();
    a.at("tidewater");
    b.at("saltmarsh");
    let mut program = s.visitor();

    // One team publishes a price and sells at it. Its other price is still a draft.
    let publish = |draft: &Value| json!({ "prices": [{ "id": draft["id"], "version": draft["version"] }] });
    let sale = |person: Uuid| json!({ "plan_id": solo, "club_id": club, "holder_id": person, "payer_id": person, "reason": "Walked in" });
    let published = draft_price(&mut a, solo).await;
    assert_eq!(published["amount_minor"], 4900, "{published}");
    let r = a.post("/v1/prices-for-new-members/publish", publish(&published)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mut sold = sale(two);
    sold["shown"] = a.post("/v1/memberships/preview", sold.clone()).await.body["plan_price"].clone();
    let r = asked(&mut a, None, &Value::Null, &("POST", "/v1/memberships".into(), sold.clone())).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let its_sale = r.body["id"].as_str().unwrap().to_string();

    let asks = |draft: &Value| {
        let (id, published) = (draft["id"].as_str().unwrap(), published["id"].as_str().unwrap());
        let amount = json!({ "values": { "amount": { "amount_minor": 100, "currency": "USD" } } });
        [
            ("GET", format!("/v1/memberships/{its_sale}"), Value::Null),
            ("GET", format!("/v1/content/{published}"), Value::Null),
            ("GET", format!("/v1/content/{published}/history"), Value::Null),
            ("GET", format!("/v1/content/{id}"), Value::Null),
            ("POST", format!("/v1/memberships/{its_sale}/changes/preview"), json!({ "kind": "cancel" })),
            ("POST", format!("/v1/memberships/{its_sale}/changes"), json!({ "kind": "cancel", "reason": "x" })),
            ("PATCH", format!("/v1/content/{id}/draft"), amount),
            ("POST", format!("/v1/content/{id}/publish"), json!({})),
            ("POST", "/v1/prices-for-new-members/publish".into(), publish(draft)),
        ]
    };
    // Selling and changing a membership are for a person who signed in. A key is asked for the rest.
    let takes_a_person = |(method, path, _): &(&str, String, Value)| *method == "POST" && path.starts_with("/v1/memberships") && !path.ends_with("/preview");
    let lists = [
        format!("/v1/plans-for-sale?club_id={club}"),
        "/v1/prices-for-new-members".into(),
        format!("/v1/prices-for-new-members?club_id={club}"),
        "/v1/prices-for-new-members/step".into(),
    ]
    .map(|path| ("GET", path, Value::Null));
    let family = draft_price(&mut a, ids[2]).await;
    assert_eq!(family["amount_minor"], 9000, "{family}");
    let version = &family["version"];

    let before = (everything(&of_a.pool).await, everything(&of_b.pool).await, prices(&of_a.pool).await, prices(&of_b.pool).await);
    // What opens the first team opens nothing at the address of the other, whatever is asked for.
    let mut stranger = s.visitor();
    stranger.jars.insert(format!("saltmarsh.{BASE}"), a.cookies_of("tidewater"));
    for ask in asks(&family).iter().chain(&lists) {
        for (v, key) in [(&mut stranger, None), (&mut program, Some(&*key_a))] {
            let r = asked(v.at("saltmarsh"), key, version, ask).await;
            assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("signed_out")), "{} {}: {}", ask.0, ask.1, r.body);
        }
    }
    for (v, key) in [(&mut b, None), (&mut program, Some(&*key_b))] {
        v.at("saltmarsh");
        // By id there is nothing of the first team here, for somebody who may do everything.
        for ask in asks(&family).iter().filter(|ask| key.is_none() || !takes_a_person(ask)) {
            let r = asked(v, key, version, ask).await;
            assert_eq!((r.status.as_u16(), &r.body["type"]), (404, &json!("not_found")), "{} {}: {}", ask.0, ask.1, r.body);
        }
        // The same questions about the same plan and club are answered with this team's own prices.
        let [plans, page, at_club, step] = &lists;
        let plans = asked(v, key, version, plans).await.body;
        assert_eq!(price_at_the_desk(&plans, solo), Value::Null, "{plans}");
        for ask in [page, at_club] {
            let page = asked(v, key, version, ask).await.body;
            let mut drafts: Vec<i64> = page["prices"].as_array().unwrap().iter().map(|p| p["amount_minor"].as_i64().unwrap()).collect();
            drafts.sort_unstable();
            assert_eq!(drafts, [6100, 9900], "{page}");
        }
        assert_eq!(asked(v, key, version, step).await.body["text"], "Prices for new members: 0 of 2 published.");
        for ask in ["/v1/memberships/preview", "/v1/memberships"].map(|path| ("POST", path.to_string(), sale(four))) {
            if key.is_some() && takes_a_person(&ask) {
                continue;
            }
            let r = asked(v, key, version, &ask).await;
            assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("no_price")), "{}: {}", ask.1, r.body);
        }
    }
    assert_eq!((everything(&of_a.pool).await, everything(&of_b.pool).await, prices(&of_a.pool).await, prices(&of_b.pool).await), before);

    // With a price of its own the second team sells at that one, and not at what the first was shown.
    let own = draft_price(&mut b, solo).await;
    let r = b.post("/v1/prices-for-new-members/publish", publish(&own)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mut wish = sale(four);
    wish["shown"] = sold["shown"].clone();
    let r = asked(&mut b, None, version, &("POST", "/v1/memberships".into(), wish.clone())).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("price_changed")), "{}", r.body);
    for (v, key) in [(&mut b, None), (&mut program, Some(&*key_b))] {
        // Somebody of the first team is nobody here.
        let r = asked(v, key, version, &("POST", "/v1/memberships/preview".into(), sale(two))).await;
        assert!([404, 422].contains(&r.status.as_u16()), "{} {}", r.status, r.body);
    }
    wish["shown"] = b.post("/v1/memberships/preview", wish.clone()).await.body["plan_price"].clone();
    assert_eq!(wish["shown"]["price_minor"], 6100, "{}", wish["shown"]);
    let r = asked(&mut b, None, version, &("POST", "/v1/memberships".into(), wish)).await;
    assert_eq!(r.status, 201, "{}", r.body);

    // New files for one team change its draft and nothing of the other, in either direction. The price of somebody who came along
    // changes without a question only where the other system still charges.
    for of in [&of_a, &of_b] {
        sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
            .bind(club)
            .execute(&of.pool)
            .await
            .unwrap();
    }
    let theirs = (everything(&of_b.pool).await, prices(&of_b.pool).await);
    bring_members(&of_a, ids, [(one, "52.00"), (two, "95.00")]).await;
    assert_eq!((everything(&of_b.pool).await, prices(&of_b.pool).await), theirs);
    let family = draft_price(&mut a, ids[2]).await;
    assert_eq!(family["amount_minor"], 9500, "{family}");
    let theirs = (everything(&of_a.pool).await, prices(&of_a.pool).await);
    bring_members(&of_b, ids, [(three, "64.00"), (four, "97.00")]).await;
    assert_eq!((everything(&of_a.pool).await, prices(&of_a.pool).await), theirs);
    assert_eq!(draft_price(&mut b, ids[2]).await["amount_minor"], 9700);
    for (v, price) in [(&mut a, 4900), (&mut b, 6100)] {
        let plans = v.get(&lists[0].1).await.body;
        assert_eq!(price_at_the_desk(&plans, solo), price, "{plans}");
    }

    // At home all of it is there, so it was the wall that said no.
    for (v, key) in [(&mut a, None), (&mut program, Some(&*key_a))] {
        v.at("tidewater");
        for ask in asks(&family).iter().chain(&lists).filter(|ask| key.is_none() || !takes_a_person(ask)) {
            let r = asked(v, key, &family["version"], ask).await;
            assert!(![400, 401, 404].contains(&r.status.as_u16()), "{} {}: {} {}", ask.0, ask.1, r.status, r.body);
            assert!(ask.0 != "GET" || r.status == 200, "{}: {} {}", ask.1, r.status, r.body);
        }
    }
    s.end().await;
}

/// What waits for others is looked at for each team by itself, in its own database.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_regular_work_on_payments_is_done_for_each_team(pool: PgPool) {
    let s = Server::new(pool).await;
    for address in ["tidewater", "lakeside"] {
        s.team(address, "ada@example.com").await;
    }
    let apps = [s.app("tidewater").await, s.app("lakeside").await];
    let (club, run) = (Uuid::now_v7(), Uuid::now_v7());
    // The same ids in both, so that a mix up would show.
    for app in &apps {
        sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'Europe/Amsterdam', 'EUR', 'NL')")
            .bind(club)
            .execute(&app.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO billing.proof_run (id, club_id, next_run, started_by) VALUES ($1, $2, '2030-02-01', '{}')")
            .bind(run)
            .bind(club)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let state = async |app: &App| sqlx::query_scalar::<_, String>("SELECT state FROM billing.proof_run").fetch_one(&app.pool).await.unwrap();
    apps[0].run(Job::Prove(run), None).await.unwrap();
    assert_eq!((state(&apps[0]).await.as_str(), state(&apps[1]).await.as_str()), ("done", "running"));
    s.teams.tidy_all().await.unwrap();
    apps[1].run(Job::Prove(run), None).await.unwrap();
    assert_eq!(state(&apps[1]).await, "done");

    // Billing runs nobody is at any more. Something holds the one of the first team, and the other goes on.
    for app in &apps {
        sqlx::query("INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_by, started_at) VALUES ($1, $2, '2030-01-01', '2030-01-31', 'running', '{}', '{}', now())")
            .bind(run)
            .bind(club)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let mut stuck = apps[0].pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM billing.run FOR UPDATE").execute(&mut *stuck).await.unwrap();
    let billed = async |app: &App| {
        sqlx::query_scalar::<_, String>("SELECT state FROM billing.run ORDER BY period_start DESC LIMIT 1").fetch_one(&app.pool).await.unwrap()
    };
    let ends = async |app: &App| {
        for _ in 0..600 {
            if billed(app).await == "done" {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let stands: Vec<(chrono::NaiveDate, String, Option<String>)> =
            sqlx::query_as("SELECT period_start, state, failure FROM billing.run ORDER BY 1").fetch_all(&app.pool).await.unwrap();
        panic!("the billing run did not end: {stands:?}");
    };
    // A server that does its jobs itself, as a real one does.
    let busy = Server::of(App { work: Work::Here, ..s.main.clone() }).await;
    let work = tokio::spawn({
        let teams = busy.teams.clone();
        async move { teams.tidy_all().await }
    });
    ends(&apps[1]).await;
    assert_eq!(billed(&apps[0]).await, "running");
    stuck.commit().await.unwrap();
    work.await.unwrap().unwrap();
    // Whoever gave up in the meantime is taken up by the next regular work.
    busy.teams.tidy_all().await.unwrap();
    ends(&apps[0]).await;

    // The work of the first team fails altogether, and the other team's is done.
    sqlx::query("ALTER TABLE platform.import_batch RENAME TO gone").execute(&owner_of(&s, "tidewater").await).await.unwrap();
    assert!(apps[0].run(Job::Tidy, None).await.is_err());
    sqlx::query("INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_by, started_at) VALUES ($1, $2, '2030-02-01', '2030-02-28', 'running', '{}', '{}', now())")
        .bind(Uuid::now_v7())
        .bind(club)
        .execute(&apps[1].pool)
        .await
        .unwrap();
    busy.teams.tidy_all().await.unwrap();
    ends(&apps[1]).await;
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_sets_up_what_is_its_own_and_nothing_of_the_server(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let r = a.at("tidewater").get("/v1/setup").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let steps = r.body["steps"].as_array().unwrap();
    let has = |code: &str| steps.iter().find(|s| s["code"] == code);
    // Whoever runs the server looks after these.
    for code in ["address", "alarms", "backups"] {
        assert!(has(code).is_none(), "{code}");
    }
    for code in ["payments", "test_payment"] {
        let step = has(code).unwrap();
        assert_eq!((&step["state"], &step["on_today"]), (&json!("not_yet"), &json!(false)), "{step}");
    }
    assert_eq!((&r.body["next"], &r.body["can_look"]), (&json!("administrator"), &json!(false)));
    assert_eq!(a.post("/v1/setup/look", json!({})).await.status, 409);
    s.end().await;
}

/// The hardest case: one person, one email, and one directory that both teams use in the same way.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_person_in_two_teams_has_nothing_of_one_at_the_other(pool: PgPool) {
    let s = Server::new(pool).await;
    let p = Provider::start().await;
    p.person(json!({ "sub": "u-ada", "email": "ada@example.com", "name": "Ada" }));
    let mut ways = HashMap::new();
    let mut owners = HashMap::new();
    for team in ["tidewater", "saltmarsh"] {
        let mut ada = s.team(team, "ada@example.com").await;
        let home = format!("https://{team}.{BASE}");
        let provider = json!({ "kind": "openid", "name": "Work", "issuer": p.issuer, "client_id": CLIENT, "client_secret": provider::SECRET, "address": home, "domains": ["example.com"] });
        let added = ada.at(team).post("/v1/sign-in/providers", provider).await;
        assert_eq!(added.status, 201, "{}", added.body);
        let way = added.body["id"].as_str().unwrap().to_string();
        let begun = ada.post("/v1/session/begin", json!({ "purpose": "try", "way": way, "address": home })).await;
        assert_eq!(begun.status, 200, "{}", begun.body);
        let (state, code) = p.visit(begun.body["url"].as_str().unwrap());
        let tried = ada.post("/v1/session/return", json!({ "state": state, "code": code })).await;
        assert_eq!((tried.status.as_u16(), &tried.body["done"]), (200, &json!(true)), "{}", tried.body);
        assert_eq!(ada.post(&format!("/v1/sign-in/providers/{way}/on"), json!({})).await.status, 200);
        ways.insert(team, way);
        owners.insert(team, ada);
    }
    let sessions = "SELECT count(*) FROM platform.staff_session";
    let second = s.app("saltmarsh").await.pool;
    let before: i64 = sqlx::query_scalar(sessions).fetch_one(&second).await.unwrap();
    let first = |way: &str| json!({ "purpose": "sign_in", "way": way, "address": format!("https://tidewater.{BASE}") });

    // Halfway: begun at the first, and brought to the second with its cookie.
    let mut ada = s.visitor();
    let begun = ada.at("tidewater").post("/v1/session/begin", first(&ways["tidewater"])).await;
    let (state, code) = p.visit(begun.body["url"].as_str().unwrap());
    let back = json!({ "state": state, "code": code });
    let mut copied = s.visitor();
    copied.jars.insert(format!("saltmarsh.{BASE}"), ada.cookies_of("tidewater"));
    let refused = copied.at("saltmarsh").post("/v1/session/return", back.clone()).await;
    assert_eq!((refused.status.as_u16(), &refused.body["type"]), (401, &json!("trip_over")));
    // Also with a trip of its own under way there, which has another state.
    assert_eq!(copied.post("/v1/session/begin", first(&ways["saltmarsh"])).await.status, 200);
    assert_eq!(copied.post("/v1/session/return", back.clone()).await.status, 401);
    // The way in of one team is not known at the other.
    assert_eq!(copied.post("/v1/session/begin", first(&ways["tidewater"])).await.status, 404);
    // Nothing was used up by that, so it ends well where it began.
    assert_eq!(ada.at("tidewater").post("/v1/session/return", back).await.status, 200);

    // Signed in at the first. The browser sends the second nothing, and a copied cookie opens nothing.
    assert_eq!(ada.at("tidewater").get("/v1/session").await.body["email"], "ada@example.com");
    assert!(!ada.jars.contains_key(&format!("saltmarsh.{BASE}")));
    copied.jars.insert(format!("saltmarsh.{BASE}"), ada.cookies_of("tidewater"));
    for path in ["/v1/session", "/v1/people", "/v1/staff"] {
        for v in [&mut ada, &mut copied] {
            let r = v.at("saltmarsh").get(path).await;
            assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("signed_out")), "{path}");
        }
    }
    let again = json!({ "purpose": "again", "address": format!("https://saltmarsh.{BASE}") });
    assert_eq!(copied.post("/v1/session/begin", again).await.status, 401);
    let after: i64 = sqlx::query_scalar(sessions).fetch_one(&second).await.unwrap();
    assert_eq!(before, after);

    // Each keeps its own: out of the first is not out of the second.
    assert_eq!(ada.at("tidewater").send("DELETE", "/v1/session", None).await.status, 200);
    assert_eq!(owners.get_mut("saltmarsh").unwrap().at("saltmarsh").get("/v1/session").await.status, 200);
    second.close().await;
    s.end().await;
}

/// Every row of every table a team has, in words.
async fn words(pool: &PgPool) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for (table, _) in everything(pool).await {
        let rows = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT t::text FROM {table} t ORDER BY 1"))).fetch_all(pool).await.unwrap();
        out.insert(table, rows);
    }
    out
}

/// Lets a real provider into the database of a team, to try what the program does then.
async fn past_the_database(s: &Server, address: &str) {
    let owner = owner_of(s, address).await;
    sqlx::query("ALTER TABLE billing.provider_account DISABLE TRIGGER closed_to_teams").execute(&owner).await.unwrap();
    owner.close().await;
}

async fn copies_of(s: &Server, team: &str) -> (Vec<teams::copies::Copied>, Vec<teams::copies::Restored>) {
    let Told::Copies { copies, restores } = s.teams.operate(Ask::Copies { team: team.into() }).await.unwrap() else { panic!() };
    (copies, restores)
}

async fn put_back(s: &Server, team: &str, from: &str) -> teams::copies::Restored {
    s.teams.operate(Ask::Restore { team: team.into(), by: "Robin".into(), from: from.into() }).await.unwrap();
    s.teams.copy_all(None).await.unwrap();
    copies_of(s, team).await.1.into_iter().find(|r| !r.practice).unwrap()
}

/// Signs somebody in again who has been in before.
async fn back_in(s: &Server, v: &mut Visitor, team: &str, email: &str) {
    let (token, _) = auth::sign_in_link(&s.app(team).await.pool, email, "Ada Moss").await.unwrap();
    assert_eq!(v.at(team).post("/v1/session", json!({ "token": token })).await.status, 204);
}

async fn last_names(app: &App) -> Vec<String> {
    sqlx::query_scalar("SELECT last_name FROM people.person ORDER BY 1").fetch_all(&app.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_team_is_put_back_and_the_others_are_not_touched(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    s.team("northwind", "cleo@example.com").await;
    bring(&s.app("tidewater").await, "Line\\nand \u{e9}").await;
    bring(&s.app("saltmarsh").await, "Birchwood").await;
    let then = s.app("tidewater").await;
    then.files.put("photos/a.webp", b"a picture".to_vec()).await.unwrap();
    let image = send_image(a.at("tidewater")).await;
    let says = about(&mut a, &image).await;
    tell(&mut a, "club_details", says, None).await;
    let shown = format!("/v1/published/images/{image}/320");
    let looks = s.visitor().at("tidewater").get(&shown).await.bytes;
    // Somebody whose place among the staff ends after the copy.
    sqlx::query("INSERT INTO platform.staff_user (id, email, name) VALUES ($1, 'gone@example.com', 'Gone')")
        .bind(Uuid::now_v7())
        .execute(&then.pool)
        .await
        .unwrap();
    let before = words(&then.pool).await;

    s.teams.copy_all(None).await.unwrap();
    let (copies, restores) = copies_of(&s, "tidewater").await;
    assert_eq!((copies.len(), restores.len()), (1, 1));
    assert!(copies[0].rows > 0 && copies[0].bytes > 0);
    // The next round tries whether each of them can be put back.
    s.teams.copy_all(None).await.unwrap();
    let (copies, restores) = copies_of(&s, "tidewater").await;
    assert!(copies.len() == 1 && copies[0].proved_at.is_some(), "one a day, and proven: {restores:?}");
    assert!(restores[0].practice && restores[0].state == "done");
    assert_eq!(words(&s.app("tidewater").await.pool).await, before, "trying it changes nothing");

    // Things go wrong in the team.
    sqlx::query("UPDATE people.person SET last_name = 'Wrong'").execute(&then.pool).await.unwrap();
    sqlx::query("UPDATE platform.staff_user SET disabled_at = now() WHERE email = 'gone@example.com'").execute(&then.pool).await.unwrap();
    then.files.remove("photos/a.webp").await.unwrap();
    for key in then.files.list(&format!("images/{image}")).await.unwrap() {
        then.files.remove(&key).await.unwrap();
    }
    assert_eq!(s.visitor().at("tidewater").get(&shown).await.status, 404);
    let kept = ["saltmarsh", "northwind"];
    let mut others = vec![];
    for team in &kept {
        others.push((name_of(&s, team).await, words(&s.app(team).await.pool).await));
    }

    let done = put_back(&s, "tidewater", &copies[0].id.to_string()).await;
    assert_eq!((done.state.as_str(), &done.problem), ("done", &None));
    let now = s.app("tidewater").await;
    let after = words(&now.pool).await;
    for (table, rows) in &before {
        // Who may come in and what was done stay as they are now.
        if !["platform.staff_", "platform.audit_log", "platform.sign_in_", "platform.help_grant"].iter().any(|t| table.starts_with(t)) {
            assert_eq!(&after[table], rows, "{table}");
        }
    }
    assert_eq!(now.files.get("photos/a.webp").await.unwrap().unwrap(), b"a picture");
    let again = s.visitor().at("tidewater").get(&shown).await;
    assert_eq!((again.status.as_u16(), again.bytes), (200, looks));
    let (off,): (bool,) =
        sqlx::query_as("SELECT disabled_at IS NOT NULL FROM platform.staff_user WHERE email = 'gone@example.com'").fetch_one(&now.pool).await.unwrap();
    assert!(off, "somebody who was sent away does not come back with an old copy");
    for (team, (name, rows)) in kept.iter().zip(&others) {
        assert_eq!((&name_of(&s, team).await, &words(&s.app(team).await.pool).await), (name, rows), "{team}");
    }
    // Everybody signs in again, in this team only. The way it guards itself is back too.
    assert_eq!(a.at("tidewater").get("/v1/people").await.status, 401);
    assert_eq!(b.at("saltmarsh").get("/v1/people").await.status, 200);
    back_in(&s, &mut a, "tidewater", "ada@example.com").await;
    let log = a.get("/v1/audit-log").await.body.to_string();
    assert!(log.contains("team.restored") && log.contains("Robin"), "{log}");
    assert!(sqlx::query("UPDATE platform.audit_log SET action = 'x'").execute(&now.pool).await.is_err());
    let guards =
        "SELECT (SELECT count(*) FROM pg_trigger WHERE NOT tgisinternal AND tgenabled = 'O'), (SELECT count(*) FROM pg_trigger WHERE NOT tgisinternal),
         (SELECT count(*) FROM pg_constraint WHERE contype = 'f' AND convalidated)";
    let of_it: (i64, i64, i64) = sqlx::query_as(guards).fetch_one(&now.pool).await.unwrap();
    assert_eq!(of_it, sqlx::query_as(guards).fetch_one(&s.app("saltmarsh").await.pool).await.unwrap());
    assert_eq!(of_it.0, of_it.1);

    // It can be taken back, which brings the later state again.
    let back = put_back(&s, "tidewater", "before").await;
    assert_eq!((back.state.as_str(), &back.problem), ("done", &None));
    assert_eq!(last_names(&s.app("tidewater").await).await, ["Wrong"]);
    // What was replaced is thrown away after a month.
    sqlx::query("UPDATE platform.team_database SET ends_at = now() - interval '1 second' WHERE state = 'kept'").execute(&s.main.pool).await.unwrap();
    s.teams.keep().await.unwrap();
    let (left,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM platform.team_database WHERE state IN ('kept', 'loading', 'ending')").fetch_one(&s.main.pool).await.unwrap();
    assert_eq!(left, 0);
    assert_eq!(last_names(&s.app("tidewater").await).await, ["Wrong"]);
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_old_copy_gives_nobody_a_region_back(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    s.team("saltmarsh", "ben@example.com").await;
    let then = s.app("tidewater").await;
    let [north, south, pier, east, omar, maya] = [0; 6].map(|_| Uuid::now_v7());
    let club = "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, $2, 'America/New_York', 'USD', 'US')";
    for (id, name) in [(north, "Tidewater North"), (south, "Tidewater South")] {
        sqlx::query(club).bind(id).bind(name).execute(&then.pool).await.unwrap();
    }
    for (id, name) in [(omar, "omar"), (maya, "maya")] {
        let sql = "INSERT INTO platform.staff_user (id, email, name) VALUES ($1, $2 || '@example.com', $2)";
        sqlx::query(sql).bind(id).bind(name).execute(&then.pool).await.unwrap();
    }
    sqlx::query("INSERT INTO platform.region (id, name) VALUES ($1, 'East')").bind(east).execute(&then.pool).await.unwrap();
    let into = "INSERT INTO platform.club_region (club_id, region_id) VALUES ($1, $2)";
    for id in [north, south] {
        sqlx::query(into).bind(id).bind(east).execute(&then.pool).await.unwrap();
    }
    for id in [omar, maya] {
        sqlx::query("INSERT INTO platform.role_over (staff_user_id, role_id, region_id) SELECT $1, id, $2 FROM platform.role WHERE name = 'Front desk'")
            .bind(id)
            .bind(east)
            .execute(&then.pool)
            .await
            .unwrap();
    }
    s.teams.copy_all(None).await.unwrap();

    // Since then Omar lost the role, South left the region, and a new club came into it.
    sqlx::query("DELETE FROM platform.role_over WHERE staff_user_id = $1").bind(omar).execute(&then.pool).await.unwrap();
    sqlx::query("DELETE FROM platform.club_region WHERE club_id = $1").bind(south).execute(&then.pool).await.unwrap();
    sqlx::query(club).bind(pier).bind("Tidewater Pier").execute(&then.pool).await.unwrap();
    sqlx::query(into).bind(pier).bind(east).execute(&then.pool).await.unwrap();
    let copy = copies_of(&s, "tidewater").await.0[0].id.to_string();
    let done = put_back(&s, "tidewater", &copy).await;
    assert_eq!((done.state.as_str(), &done.problem), ("done", &None));
    let now = s.app("tidewater").await;
    let clubs: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.club ORDER BY 1").fetch_all(&now.pool).await.unwrap();
    assert_eq!(clubs, ["Tidewater North", "Tidewater South"], "the clubs are those of the copy");
    let held: Vec<(Uuid, Vec<Uuid>)> =
        sqlx::query_as("SELECT staff_user_id, clubs FROM platform.staff_role WHERE region_id IS NOT NULL").fetch_all(&now.pool).await.unwrap();
    assert_eq!(held, [(maya, vec![north])], "and the rights are those of now");
    let theirs: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.region").fetch_one(&s.app("saltmarsh").await.pool).await.unwrap();
    assert_eq!(theirs, 0);
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_that_is_not_whole_changes_nothing(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    s.team("saltmarsh", "ben@example.com").await;
    bring(&s.app("tidewater").await, "Alderton").await;
    s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&s, "tidewater").await.0[0].id.to_string();
    let before = words(&s.app("tidewater").await.pool).await;
    // A copy of one team is unknown to another.
    for (team, from) in [("saltmarsh", copy.as_str()), ("tidewater", "before"), ("tidewater", "harbor_team_0000000000000000")] {
        assert!(s.teams.operate(Ask::Restore { team: team.into(), by: "Robin".into(), from: from.into() }).await.is_err(), "{team} {from}");
    }
    assert!(s.teams.operate(Ask::Restore { team: "tidewater".into(), by: " ".into(), from: copy.clone() }).await.is_err());

    let (id,): (Uuid,) = sqlx::query_as("SELECT id FROM platform.team WHERE address = 'tidewater'").fetch_one(&s.main.pool).await.unwrap();
    let place = format!("copies/data/{id}/{copy}");
    let part = format!("{place}/people.person.0.zip");
    let good = s.main.files.get(&part).await.unwrap().unwrap();
    // A row that is missing, a part that is missing, a part of something else, and a copy that was cut off.
    let empty = s.main.files.get(&format!("{place}/platform.role.0.zip")).await.unwrap().unwrap();
    for broken in [Some(good[..good.len() / 2].to_vec()), None, Some(empty)] {
        match broken {
            Some(bytes) => s.main.files.put(&part, bytes).await.unwrap(),
            None => s.main.files.remove(&part).await.unwrap(),
        }
        let done = put_back(&s, "tidewater", &copy).await;
        assert!(done.state == "failed" && done.problem.is_some());
    }
    s.main.files.put(&part, good).await.unwrap();
    let list = format!("{place}/manifest.json");
    let manifest = s.main.files.get(&list).await.unwrap().unwrap();
    let mut wrong: Value = serde_json::from_slice(&manifest).unwrap();
    wrong["tables"].as_array_mut().unwrap().iter_mut().find(|t| t["name"] == "people.person").unwrap()["sha256"] = json!("0");
    s.main.files.put(&list, wrong.to_string().into_bytes()).await.unwrap();
    assert!(put_back(&s, "tidewater", &copy).await.problem.unwrap().contains("people.person"));
    s.main.files.remove(&list).await.unwrap();
    assert!(put_back(&s, "tidewater", &copy).await.problem.unwrap().contains("cut off"));
    // The team worked on all the while.
    assert_eq!(words(&s.app("tidewater").await.pool).await, before);

    // The program stopped in the middle of one: nobody could get in, and a database was half full.
    s.main.files.put(&list, manifest).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("ALTER ROLE {} NOLOGIN", name_of(&s, "tidewater").await))).execute(&s.main.pool).await.unwrap();
    s.teams.operate(Ask::Restore { team: "tidewater".into(), by: "Robin".into(), from: copy.clone() }).await.unwrap();
    assert!(s.teams.operate(Ask::Restore { team: "tidewater".into(), by: "Robin".into(), from: copy }).await.is_err(), "one at a time");
    sqlx::query("UPDATE platform.team_restore SET state = 'loading', tries = 3 WHERE state = 'asked' AND NOT practice").execute(&s.main.pool).await.unwrap();
    s.teams.copy_all(None).await.unwrap();
    let last = copies_of(&s, "tidewater").await.1.into_iter().find(|r| !r.practice).unwrap();
    assert!(last.state == "failed" && last.problem.unwrap().contains("cut off 3 times"));
    assert_eq!(words(&s.app("tidewater").await.pool).await, before);
    s.end().await;
}

async fn name_of(s: &Server, address: &str) -> String {
    sqlx::query_scalar("SELECT database FROM platform.team WHERE address = $1").bind(address).fetch_one(&s.main.pool).await.unwrap()
}

/// The code in the newest email to somebody, and the half the page was given.
async fn code_for(v: &mut Visitor, email: &str) -> (String, String) {
    let r = v.at(BASE).post("/v1/hosting/codes", json!({ "email": email })).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let text = mails(&v.files, email).await.last().cloned().unwrap_or_default();
    (r.body["id"].as_str().unwrap().into(), text.split_whitespace().next().unwrap_or_default().into())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_signs_up_alone_with_a_code(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut v = s.visitor();
    let start = v.get("/v1/hosting/start").await.body;
    assert_eq!((&start["open"], &start["terms"], &start["base"]), (&json!(true), &json!(TERMS), &json!(BASE)));
    // Before anything is proven the address can be checked, and nothing can be made.
    assert_eq!(v.get("/v1/hosting/addresses/Tidewater").await.body["address"], "tidewater");
    assert_eq!(v.get("/v1/hosting/addresses/harbor-support").await.status, 422);
    let team = json!({ "name": "Tidewater", "country": "NL", "address": "tidewater", "your_name": "Ada Moss", "agreed": true });
    assert_eq!(v.post("/v1/hosting/teams", team.clone()).await.status, 401);

    let (id, code) = code_for(&mut v, "ada@example.com").await;
    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()), "{code}");
    // The code alone is of no use, nor is the half the page has.
    for bad in [json!({ "id": NOBODY, "code": code }), json!({ "token": id }), json!({ "token": code })] {
        assert_eq!(v.post("/v1/hosting/session", bad).await.status, 401);
    }
    let wrong = if code == "000000" { "000001" } else { "000000" };
    let r = v.post("/v1/hosting/session", json!({ "id": id, "code": wrong })).await;
    assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("code")));
    assert_eq!(v.post("/v1/hosting/session", json!({ "id": id, "code": code })).await.status, 204);
    assert_eq!(v.post("/v1/hosting/session", json!({ "id": id, "code": code })).await.status, 401, "a code works once");

    // Five guesses, and then not even the right one.
    let mut guess = s.visitor();
    let (id, code) = code_for(&mut guess, "ben@example.com").await;
    let wrong = if code == "000000" { "000001" } else { "000000" };
    for _ in 0..5 {
        assert_eq!(guess.post("/v1/hosting/session", json!({ "id": id, "code": wrong })).await.status, 422);
    }
    assert_eq!(guess.post("/v1/hosting/session", json!({ "id": id, "code": code })).await.body["type"], "code_over");
    // Somebody who asks for many gets no more emails, and the ones not sent can never be right.
    for _ in 0..6 {
        code_for(&mut guess, "ben@example.com").await;
    }
    assert_eq!(mails(&s.main.files, "ben@example.com").await.len(), 5);

    let mut no = team.clone();
    no["agreed"] = json!(false);
    assert_eq!(v.post("/v1/hosting/teams", no).await.body["field"], "agreed");
    let r = v.post("/v1/hosting/teams", team).await;
    assert_eq!((r.status.as_u16(), &r.body["state"], &r.body["step"]), (201, &json!("open"), &Value::Null), "{}", r.body);
    let (terms,): (String,) = sqlx::query_as("SELECT terms FROM platform.team").fetch_one(&s.main.pool).await.unwrap();
    assert_eq!(terms, TERMS);
    v.go_in(r.body["id"].as_str().unwrap()).await;
    assert_eq!(v.get("/v1/session").await.body["name"], "Ada Moss");
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn while_sign_up_is_closed_only_who_is_invited_makes_a_team(pool: PgPool) {
    let s = Server::with(common::app(pool), false).await;
    let mut v = s.visitor();
    assert_eq!(v.get("/v1/hosting/start").await.body["open"], false);
    assert_eq!(v.post("/v1/hosting/codes", json!({ "email": "ada@example.com" })).await.status, 403);
    assert_eq!(v.get("/v1/hosting/addresses/tidewater").await.status, 401);
    v.prove("ada@example.com").await;
    assert_eq!(v.get("/v1/hosting/session").await.body["may_make"], false);
    let team = json!({ "name": "Tidewater", "country": "NL", "address": "tidewater", "your_name": "Ada", "agreed": true });
    assert_eq!(v.post("/v1/hosting/teams", team.clone()).await.body["type"], "sign_up_closed");
    assert!(s.teams.operate(Ask::Invite { email: "ada@example.com".into(), by: " ".into() }).await.is_err());
    s.teams.operate(Ask::Invite { email: " Ada@example.com".into(), by: "Robin".into() }).await.unwrap();
    assert_eq!(v.get("/v1/hosting/session").await.body["may_make"], true);
    assert_eq!(v.post("/v1/hosting/teams", team).await.status, 201);
    s.end().await;
}

async fn later(s: &Server, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).execute(&s.main.pool).await.unwrap();
    s.teams.keep().await.unwrap();
}

/// Where a team connects the app it uses today. Every team here names it the same.
const APP: &str = "/v1/feeds/harbour/app";

/// Connects the invented app with a key, and says which connection that is.
async fn connect(s: &Server, v: &mut Visitor, address: &str, key: &str) -> Uuid {
    add_the_pretend_one().unwrap();
    let app = json!({ "connector": "harbour-cloud", "settings": { "account": "tidewater", "currency": "USD", "country": "US" }, "key": key });
    let r = v.at(address).send("PUT", APP, Some(app)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    sqlx::query_scalar("SELECT id FROM platform.app_connection").fetch_one(&s.app(address).await.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_app_a_team_connects_is_read_for_that_team_alone(pool: PgPool) {
    let s = Server::new(pool).await;
    let (mut a, mut b) = (s.team("tidewater", "ada@example.com").await, s.team("saltmarsh", "ben@example.com").await);
    let (id_a, id_b) = (s.found("tidewater").await.id, s.found("saltmarsh").await.id);
    let (files, reader) = (&s.main.files, s.main.reader.as_ref().unwrap());
    let Files::Folder(folder) = files else { unreachable!() };

    let connection = connect(&s, &mut a, "tidewater", PRETEND_KEY).await;
    let kept = |team: Uuid, name: &str| folder.join("secrets/connections/teams").join(team.to_string()).join(name);
    assert!(kept(id_a, &connection.to_string()).exists() && !folder.join("secrets/connections").join(connection.to_string()).exists());
    assert_eq!(b.get("/v1/connected-apps").await.body, json!([]));
    assert_eq!(b.post(APP, json!({ "do": "try" })).await.status, 404);

    // A question of the second team about the connection of the first finds no key, and is answered where it was asked.
    let asked = Uuid::now_v7();
    let of_b = s.app("saltmarsh").await;
    let look = json!({ "ask": "look_at_app", "connection": connection, "connector": "harbour-cloud", "settings": { "account": "tidewater", "currency": "USD", "country": "US" }, "key": null, "go_on": false });
    of_b.files.put(&format!("reading/requests/{asked}.json"), look.to_string().into_bytes()).await.unwrap();
    reader.act_on_file(files, &format!("reading/requests/{id_b}/{asked}.json"), Duration::from_secs(60)).await.unwrap();
    let answer = outside::answer_to(&of_b.files, asked).await.unwrap().unwrap();
    assert!(answer.in_app.is_none() && answer.trouble.unwrap().text.contains("does not have the key"));
    assert!(outside::answer_to(&s.app("tidewater").await.files, asked).await.unwrap().is_none());

    // What is sealed for one names it, and opens with no other name or key.
    connect(&s, &mut b, "saltmarsh", PRETEND_KEY).await;
    let sealed = outside::seal_key(&s.app("tidewater").await.files, Some(id_a), connection, "a key").await.unwrap().unwrap();
    let key = |team: Uuid| harbor::sealed::Key::from_text(&std::fs::read_to_string(kept(team, "key")).unwrap()).unwrap();
    let named = |team: Uuid| format!("team/{team}/app/{connection}/reading/key");
    assert_eq!(key(id_a).open(&named(id_a), &sealed).unwrap(), b"a key");
    assert!(key(id_a).open(&named(id_b), &sealed).is_none() && key(id_b).open(&named(id_a), &sealed).is_none());

    // The clock reads for every team that follows its app, and what comes is the team's own.
    a.at("tidewater").get("/v1/connected-apps").await;
    assert_eq!(a.post(APP, json!({ "do": "keep" })).await.status, 200);
    let of_a = s.app("tidewater").await;
    assert!(files.list(&format!("incoming/{id_a}")).await.unwrap().len() > 2 && files.list(&format!("incoming/{id_b}")).await.unwrap().is_empty());
    s.teams.tidy_all().await.unwrap();
    let came = "SELECT id FROM platform.import_batch";
    let here: Vec<Uuid> = sqlx::query_scalar(came).fetch_all(&of_a.pool).await.unwrap();
    assert_eq!((here.len(), sqlx::query(came).fetch_all(&of_b.pool).await.unwrap().len()), (1, 0));
    of_a.run(Job::Check(here[0]), None).await.unwrap();
    // Nobody has said yet who charges there, so somebody of the team looks at it first.
    let sum = a.get(&format!("/v1/imports/{}", here[0])).await.body["files_sum"].clone();
    assert_eq!(a.post(&format!("/v1/imports/{}/load", here[0]), json!({ "files_sum": sum })).await.status, 202);
    of_a.run(Job::Load(here[0]), None).await.unwrap();
    assert!(!a.people("").await.is_empty() && b.people("").await.is_empty());
    // It is taken once.
    s.teams.tidy_all().await.unwrap();
    assert!(files.list(&format!("incoming/{id_a}")).await.unwrap().is_empty());
    assert_eq!(sqlx::query(came).fetch_all(&of_a.pool).await.unwrap().len(), 1);

    // The address of the reader is the same for all, so no team turns it on or off.
    assert_eq!(a.get("/v1/connections/address").await.body["can"], false);
    assert_eq!(a.send("PUT", "/v1/connections/address", Some(json!({ "on": true }))).await.status, 409);

    assert_eq!(a.send("DELETE", APP, None).await.status, 200);
    assert!(!kept(id_a, &connection.to_string()).exists());
    assert_eq!(b.get("/v1/connected-apps").await.body.as_array().unwrap().len(), 1);
    s.end().await;
}

/// Everything the server has with this team's id or database in it.
async fn traces(s: &Server, id: Uuid, database: &str) -> Vec<String> {
    let mut found = vec![];
    for (table, rows) in words(&s.main.pool).await {
        // What is kept on purpose: that there was such a team.
        if table != "platform.team_gone" && rows.iter().any(|r| r.contains(&id.to_string()) || r.contains(database)) {
            found.push(table);
        }
    }
    let Files::Folder(folder) = &s.main.files else { panic!() };
    let mut open = vec![folder.clone()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.to_string_lossy().contains(&id.to_string()) {
                found.push(path.display().to_string());
            } else if path.is_dir() {
                open.push(path);
            }
        }
    }
    let (there,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1) OR EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1)")
            .bind(database)
            .fetch_one(&s.main.pool)
            .await
            .unwrap();
    if there {
        found.push(database.into());
    }
    found
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_closes_itself_and_is_gone_after_a_month(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    bring(&s.app("tidewater").await, "Alderton").await;
    bring(&s.app("saltmarsh").await, "Birchwood").await;
    s.app("tidewater").await.files.put("photos/a.webp", b"a picture".to_vec()).await.unwrap();
    // Its day has not come. It goes all the same, because whose it was is gone.
    let years = chrono::Utc::now() + chrono::TimeDelta::days(2_000);
    s.app("tidewater").await.files.keep("documents/signed/a.pdf", b"a paper".to_vec(), years).await.unwrap();
    send_image(a.at("tidewater")).await;
    connect(&s, &mut a, "tidewater", PRETEND_KEY).await;
    s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&s, "tidewater").await.0[0].id.to_string();
    let first = name_of(&s, "tidewater").await;
    put_back(&s, "tidewater", &copy).await;
    let (id, database) = (s.found("tidewater").await.id, name_of(&s, "tidewater").await);
    back_in(&s, &mut a, "tidewater", "ada@example.com").await;
    let other = words(&s.app("saltmarsh").await.pool).await;

    // Its name has to be typed, and nobody but its administrator can do it.
    let r = a.at("tidewater").post("/v1/team/close", json!({ "name": "tidewater" })).await;
    assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("name")));
    assert_eq!(s.visitor().at("tidewater").post("/v1/team/close", json!({ "name": "Club tidewater" })).await.status, 401);
    let key = s.app("tidewater").await;
    let key = auth::create_key(&key.pool, "all", &["settings.manage".to_string()]).await.unwrap();
    let mut program = s.visitor();
    program.extra = vec![("x-api-key".into(), key)];
    assert_eq!(program.at("tidewater").post("/v1/team/close", json!({ "name": "Club tidewater" })).await.status, 403);
    assert_eq!(program.get("/v1/team").await.status, 200);

    let r = a.post("/v1/team/close", json!({ "name": "Club tidewater" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(mails(&s.main.files, "ada@example.com").await.last().unwrap().contains("Until then"));
    assert_eq!(a.get("/v1/session").await.body["type"], "closed");
    // The administrator can take it back. Somebody else sees nothing of it.
    let path = format!("/v1/hosting/teams/{id}/open");
    assert_eq!(b.at(BASE).post(&path, json!({})).await.status, 404);
    let r = a.at(BASE).post(&path, json!({})).await;
    assert_eq!((r.status.as_u16(), &r.body["state"]), (200, &json!("open")), "{}", r.body);
    assert_eq!(a.at("tidewater").people("").await, ["Cleo Alderton"]);
    assert_eq!(a.people("?search=Alderton").await, ["Cleo Alderton"]);
    let log = a.get("/v1/audit-log").await.body.to_string();
    assert!(log.contains("team.closed") && log.contains("team.opened"), "{log}");

    a.post("/v1/team/close", json!({ "name": "Club tidewater" })).await;
    later(&s, "UPDATE platform.team SET ends_at = now() + interval '1 hour' WHERE state = 'closed'").await;
    assert_eq!(a.get("/v1/session").await.body["type"], "closed", "not a day too soon");
    later(&s, "UPDATE platform.team SET ends_at = now() - interval '1 second' WHERE state = 'closed'").await;
    // The databases go in the round after.
    s.teams.keep().await.unwrap();
    for database in [&first, &database] {
        assert_eq!(traces(&s, id, database).await, Vec::<String>::new());
    }
    assert_eq!(a.get("/v1/session").await.body["type"], "no_team");
    assert!(mails(&s.main.files, "ada@example.com").await.last().unwrap().contains("is deleted"));
    // Nobody gets its address, or one that looks like it.
    let mut eve = s.visitor();
    eve.prove("eve@example.com").await;
    assert_eq!(eve.get("/v1/hosting/addresses/t1dewater").await.status, 422);
    let again = json!({ "name": "T", "country": "NL", "address": "tidewater", "your_name": "Eve", "agreed": true });
    assert_eq!(eve.post("/v1/hosting/teams", again).await.status, 422);
    assert_eq!(words(&s.app("saltmarsh").await.pool).await, other);
    s.end().await;
}

/// How many hold a lock of their own in the main database.
async fn locks(s: &Server) -> i64 {
    let sql = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
    sqlx::query_scalar(sql).fetch_one(&s.main.pool).await.unwrap()
}

/// A round that finds the lock held does nothing, so the lock has to be free as soon as the round before is over.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_round_can_begin_at_once(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut held = (0, 0, 0);
    for _ in 0..40 {
        s.teams.keep().await.unwrap();
        held.0 += locks(&s).await;
        s.teams.copy_all(None).await.unwrap();
        held.1 += locks(&s).await;
    }
    // Also after a round that failed.
    sqlx::query("ALTER TABLE platform.team_database RENAME TO away").execute(&s.main.pool).await.unwrap();
    for _ in 0..40 {
        assert!(s.teams.keep().await.is_err());
        held.2 += locks(&s).await;
    }
    sqlx::query("ALTER TABLE platform.away RENAME TO team_database").execute(&s.main.pool).await.unwrap();
    assert_eq!(held, (0, 0, 0), "after keeping, after copying, after failing");
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_nobody_uses_is_told_and_then_closed(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    let club = json!({ "name": "North", "time_zone": "Europe/Amsterdam", "currency": "EUR", "country": "NL" });
    assert_eq!(b.at("saltmarsh").post("/v1/clubs", club).await.status, 201);
    let weeks = "UPDATE platform.team SET quiet_after = now(), last_used_at = now() - interval '40 days', opened_at = now() - interval '41 days'";
    let told = async |to: &str| mails(&s.main.files, to).await.iter().filter(|m| m.contains("Nobody has used")).count();
    later(&s, weeks).await;
    later(&s, "SELECT 1").await;
    assert_eq!((told("ada@example.com").await, told("ben@example.com").await), (1, 0), "one with a club is left alone");
    assert_eq!(a.at("tidewater").get("/v1/session").await.status, 200);
    // Using it is enough to keep it.
    later(&s, "UPDATE platform.team SET quiet_after = now()").await;
    assert_eq!(a.get("/v1/session").await.status, 200);

    later(&s, weeks).await;
    later(&s, "UPDATE platform.team SET quiet_after = now(), last_used_at = now() - interval '48 days'").await;
    assert_eq!(a.get("/v1/session").await.body["type"], "closed");
    assert_eq!(b.get("/v1/session").await.status, 200);
    let mine = a.at(BASE).get("/v1/hosting/session").await.body;
    assert!(mine["teams"][0]["ends_at"].is_string(), "{mine}");
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_that_cannot_be_made_leaves_nothing_and_can_be_tried_again(pool: PgPool) {
    let mut main = common::app(pool);
    main.directory = None;
    main.reader = None;
    main.work = Work::Queue;
    main.sign_in = Arc::default();
    let s = Server::of(main).await;
    let mut v = s.visitor();
    v.prove("ada@example.com").await;
    let team = json!({ "name": "Tidewater", "country": "NL", "address": "tidewater", "your_name": "Ada", "agreed": true });
    let made = v.post("/v1/hosting/teams", team.clone()).await;
    assert_eq!((&made.body["state"], &made.body["step"]), (&json!("making"), &json!("accounts")), "{}", made.body);
    let id: Uuid = made.body["id"].as_str().unwrap().parse().unwrap();
    let database = name_of(&s, "tidewater").await;
    later(&s, "UPDATE platform.team SET created_at = now() - interval '2 days'").await;
    assert_eq!(v.get("/v1/hosting/session").await.body["teams"], json!([]));
    // The accounts go first, and that takes an answer from outside.
    let (asked,): (Uuid,) = sqlx::query_as("SELECT asked FROM platform.team").fetch_one(&s.main.pool).await.unwrap();
    let app = App {
        files: Files::Within { files: Box::new(s.main.files.clone()), place: id.to_string(), kinds: &["directory/answers", "reading/answers"] },
        ..s.main.clone()
    };
    app.files.put(&format!("directory/answers/{asked}.json"), serde_json::to_vec(&Answer::default()).unwrap()).await.unwrap();
    s.teams.keep().await.unwrap();
    assert!(!traces(&s, id, &database).await.is_empty(), "passwords of other systems may still be kept");
    app.files.put(&format!("reading/answers/{asked}.json"), serde_json::to_vec(&outside::Answer::default()).unwrap()).await.unwrap();
    s.teams.keep().await.unwrap();
    s.teams.keep().await.unwrap();
    assert_eq!(traces(&s, id, &database).await, Vec::<String>::new());
    assert!(mails(&s.main.files, "ada@example.com").await.last().unwrap().contains("could not finish"));
    assert_eq!(v.post("/v1/hosting/teams", team).await.status, 201);
    s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn invented_people_come_and_go_and_leave_nothing(pool: PgPool) {
    let s = Server::new(pool).await;
    let mut a = s.team("tidewater", "ada@example.com").await;
    let mut b = s.team("saltmarsh", "ben@example.com").await;
    let before = words(&s.app("tidewater").await.pool).await;
    assert_eq!(a.at("tidewater").send("DELETE", "/v1/team/invented", None).await.status, 409);
    assert_eq!(a.post("/v1/team/invented", json!({})).await.status, 202);
    assert_eq!(a.post("/v1/team/invented", json!({})).await.status, 409);
    assert_eq!(a.get("/v1/team").await.body["doing"], "invented");
    s.teams.copy_all(None).await.unwrap();
    // Nobody had to sign in again, and only this team has them.
    let now = a.get("/v1/team").await.body;
    assert_eq!((&now["invented"], &now["doing"], &now["failed"]), (&json!(true), &Value::Null, &json!(false)), "{now}");
    let people = a.get("/v1/people").await.body["people"].as_array().unwrap().len();
    assert!(people > 10, "{people}");
    assert_eq!(b.at("saltmarsh").get("/v1/people").await.body["people"], json!([]));
    // The plans, pages and images come with them.
    let items = a.get("/v1/content").await.body["items"].as_array().unwrap().len();
    assert!(items > 10, "{items}");
    let images = a.get("/v1/content/images").await.body["images"].clone();
    let photo = format!("/v1/content/images/{}/320", images[0]["id"].as_str().unwrap());
    assert_eq!(a.get(&photo).await.status, 200);
    let theirs = b.get("/v1/content").await.body["items"].as_array().unwrap().len();
    assert_eq!(
        (theirs, &b.get("/v1/content/images").await.body["images"]),
        (before["catalog.item"].len(), &json!([])),
        "the rules every organization begins with"
    );
    assert_eq!(b.get(&photo).await.status, 404);
    // Nothing is sent to people who are not there, whatever happens to them.
    let looks = s.app("tidewater").await;
    let person: Uuid = sqlx::query_scalar("SELECT person_id FROM people.person_contact LIMIT 1").fetch_one(&looks.pool).await.unwrap();
    let going = async || {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT count(*) FILTER (WHERE state IN ('waiting', 'sending')), count(*) FILTER (WHERE state = 'sent') FROM messages.message",
        )
        .fetch_one(&looks.pool)
        .await
        .unwrap()
    };
    // Their invented past has messages in it that say they were sent.
    let (_, past) = going().await;
    happens(&looks, person).await;
    looks.run(Job::Tidy, None).await.unwrap();
    looks.run(Job::Route, None).await.unwrap();
    let Files::Folder(folder) = &s.main.files else { unreachable!() };
    assert_eq!((going().await, folder.join("outbox").exists(), folder.join("outgoing").exists()), ((0, past), false, false));
    let told: i64 = sqlx::query_scalar("SELECT count(*) FROM messages.message WHERE state = 'would_send'").fetch_one(&looks.pool).await.unwrap();
    assert!(told > 0, "what would have been sent can be read");
    // Somebody invited while looking around stays.
    let app = s.app("tidewater").await;
    assert_eq!(words(&app.pool).await["platform.staff_user"].len(), 1, "no invented staff who could sign in");
    sqlx::query("INSERT INTO platform.staff_user (id, email, name) VALUES ($1, 'cleo@example.com', 'Cleo')")
        .bind(Uuid::now_v7())
        .execute(&app.pool)
        .await
        .unwrap();

    assert_eq!(a.send("DELETE", "/v1/team/invented", None).await.status, 202);
    s.teams.copy_all(None).await.unwrap();
    assert_eq!(a.get("/v1/team").await.body["invented"], false);
    let after = words(&s.app("tidewater").await.pool).await;
    let ours = ["platform.staff_", "platform.sign_in_", "platform.audit_log", "platform.outbox_event"];
    for (table, rows) in before.iter().filter(|(t, _)| !ours.iter().any(|o| t.starts_with(o))) {
        // Rows every database begins with carry the time it was made.
        assert_eq!(after[table].len(), rows.len(), "{table}");
    }
    assert_eq!(after["platform.staff_user"].len(), 2);
    assert_eq!(a.get("/v1/people").await.body["people"], json!([]));
    assert_eq!(a.get(&photo).await.status, 404);

    // Not for a team that has begun, if only with an image.
    let mut c = s.team("northwind", "cleo@example.com").await;
    let image = send_image(&mut c).await;
    assert_eq!(c.post("/v1/team/invented", json!({})).await.status, 409);
    assert_eq!(c.get(&format!("/v1/content/images/{image}/320")).await.status, 200);
    let club = json!({ "name": "North", "time_zone": "Europe/Amsterdam", "currency": "EUR", "country": "NL" });
    assert_eq!(a.post("/v1/clubs", club.clone()).await.status, 201);
    assert_eq!(a.post("/v1/team/invented", json!({})).await.status, 409);
    // Nor when the club came while they were on their way.
    assert_eq!(b.post("/v1/team/invented", json!({})).await.status, 202);
    assert_eq!(b.post("/v1/clubs", club).await.status, 201);
    s.teams.copy_all(None).await.unwrap();
    let now = b.get("/v1/team").await.body;
    assert_eq!((&now["invented"], &now["failed"]), (&json!(false), &json!(true)), "{now}");
    assert_eq!(b.get("/v1/clubs").await.body.as_array().unwrap().len(), 1);
    s.end().await;
}

async fn happens(app: &App, person: Uuid) {
    let mut tx = app.pool.begin().await.unwrap();
    harbor::change::event(&mut tx, &actor(), "person.created", ("person", person), 1, json!({})).await.unwrap();
    tx.commit().await.unwrap();
}

/// A desk in a team, with a paper that Ada has to sign.
async fn desk_in(s: &Server, address: &str) -> Place {
    let p = place_in(s.app(address).await).await;
    let waiver = p.template("waiver", "Waiver", "I, {{signer}}, agree for {{full_name}}.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver, "stops_entry": true })).await;
    p
}

/// The secret of a new link for Ada, and where it leads.
async fn sign_link(p: &Place) -> (String, String) {
    let body = json!({ "address": "https://elsewhere.example.com", "club_id": p.club });
    let url = p.made(&format!("/v1/people/{}/sign-links", p.ada), body).await["url"].as_str().unwrap().to_string();
    let (page, secret) = url.split_once('#').unwrap();
    (page.into(), secret.into())
}

/// A machine that is paired: its id and its key.
async fn machine(p: &Place, name: &str) -> (Uuid, String) {
    let made = p.made("/v1/access/machines", json!({ "point_id": p.desk, "club_id": p.club, "name": name, "kind": "desk" })).await;
    let paired = Client::new(&p.app).with("x-harbor-pair", made["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await;
    assert_eq!(paired.status, 200, "{}", paired.body);
    (paired.body["machine_id"].as_str().unwrap().parse().unwrap(), paired.body["key"].as_str().unwrap().into())
}

async fn opens(p: &Place, key: &str) -> u16 {
    Client::new(&p.app).with("x-harbor-machine", key).get("/v1/machine/allow-list").await.status.as_u16()
}

/// Makes the list of who did what two hours older, so that its newest hour can be sealed.
async fn age_the_log(s: &Server, address: &str) {
    let owner = owner_of(s, address).await;
    for sql in [
        "ALTER TABLE platform.audit_log DISABLE TRIGGER USER",
        "UPDATE platform.audit_log SET occurred_at = occurred_at - interval '2 hours'",
        "ALTER TABLE platform.audit_log ENABLE TRIGGER USER",
    ] {
        sqlx::query(sql).execute(&owner).await.unwrap();
    }
    owner.close().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_messages_doors_and_webhooks_stay_in_their_team(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    s.team("saltmarsh", "ben@example.com").await;
    let (a, b) = (desk_in(&s, "tidewater").await, desk_in(&s, "saltmarsh").await);
    let Files::Folder(folder) = &s.main.files else { unreachable!() };
    let [of_a, of_b] = [&a, &b].map(|p| p.app.team.as_ref().unwrap().id);

    // A link to sign leads to the address of its own team, whatever was asked for, and opens nothing at the other.
    let (page, secret) = sign_link(&a).await;
    assert!(page.starts_with(&format!("https://tidewater.{BASE}/")), "{page}");
    let [own, other] = [&a, &b].map(|p| Client::new(&p.app).with("x-harbor-link", &secret));
    assert_eq!(other.get("/v1/sign").await.status, 401);
    agrees(&own).await;
    let paper = own.get("/v1/sign").await.body["papers"][0].clone();
    let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"],
        "name": "Ada Moss", "agreed": true, "may_sign": true, "answers": {} });
    assert_eq!(other.send("POST", "/v1/sign", Some(body.clone())).await.status, 401);
    let signed = own.send("POST", "/v1/sign", Some(body)).await;
    assert_eq!(signed.status, 200, "{}", signed.body);

    // The signed paper lies locked under its own team.
    let (paper, key): (Uuid, String) = sqlx::query_as("SELECT id, object_key FROM documents.document").fetch_one(&a.app.pool).await.unwrap();
    assert!(folder.join(format!("kept/{of_a}/{key}")).is_file(), "{key}");
    assert!(a.app.files.get(&key).await.unwrap().is_some() && b.app.files.get(&key).await.unwrap().is_none());
    let file = format!("/v1/documents/{paper}/file");
    assert_eq!((a.staff.get(&file).await.status.as_u16(), b.staff.get(&file).await.status.as_u16()), (200, 404));
    assert_eq!(b.one::<i64>("SELECT count(*) FROM documents.document").await, 0);
    for climb in [format!("kept/{of_a}/{key}"), format!("../{of_a}/{key}"), format!("documents/signed/../../../{of_a}/{key}")] {
        assert!(!matches!(b.app.files.get(&climb).await, Ok(Some(_))), "{climb}");
        assert!(b.app.files.keep(&climb, vec![], chrono::Utc::now()).await.is_err(), "{climb}");
    }

    // The code on a phone is signed with a key of its own team, and a machine knows only its own Harbor.
    let code = a.staff.get(&format!("/v1/people/{}/entry-code", a.ada)).await.body["code"].as_str().unwrap().to_string();
    assert_eq!((a.scan(&code).await["kind"].clone(), b.scan(&code).await["kind"].clone()), (json!("person"), json!("unknown")));
    let (_, key) = machine(&a, "Left").await;
    assert_eq!((opens(&a, &key).await, opens(&b, &key).await), (200, 401));

    // Each writes to its own people, from its own way out, and says so in its own name.
    for (p, team) in [(&a, of_a), (&b, of_b)] {
        p.sends().await;
        happens(&p.app, p.ada).await;
        p.app.run(Job::Route, None).await.unwrap();
        let sent: Uuid = p.one("SELECT id FROM messages.message WHERE kind = 'welcome' AND state = 'sent'").await;
        assert!(folder.join(format!("outbox/{team}/{sent}.json")).is_file());
    }
    let adapter = json!({ "name": "Own sender", "kind": "webhook", "channel": "email", "url": "https://mail.invalid/out" });
    let made = a.made("/v1/message-adapters", adapter).await;
    let word = json!({ "type": "came_back", "address": "ada@example.com" });
    let text = word.to_string();
    let signed = harbor::outside::sign(&[made["secret"].as_str().unwrap()], chrono::Utc::now().timestamp(), &text);
    let path = format!("/v1/message-adapters/{}/word", id(&made["adapter"]));
    let tells = async |p: &Place| Client::new(&p.app).with("harbor-signature", &signed).send("POST", &path, Some(word.clone())).await.status.as_u16();
    assert_eq!((tells(&b).await, tells(&a).await), (401, 200));
    assert_eq!(b.staff.get("/v1/message-stops").await.body, json!([]), "the same address at the other is still written to");

    // A webhook of one hears of nothing at the other.
    let hook = a.made("/v1/webhooks", json!({ "name": "Books", "url": "https://books.invalid/hook", "events": ["person.created"] })).await;
    let hook = id(&hook["endpoint"]);
    happens(&b.app, b.ada).await;
    for p in [&a, &b] {
        p.app.run(Job::Route, None).await.unwrap();
    }
    assert_eq!(a.staff.get(&format!("/v1/webhooks/{hook}/deliveries")).await.body["deliveries"], json!([]));
    assert_eq!(b.staff.get(&format!("/v1/webhooks/{hook}/deliveries")).await.status, 404);

    // The seals of the two lists of who did what stand apart, and each is true.
    for (p, address, team) in [(&a, "tidewater", of_a), (&b, "saltmarsh", of_b)] {
        age_the_log(&s, address).await;
        harbor::seal::run(&p.app).await.unwrap();
        assert!(folder.join(format!("kept/{team}/seals")).is_dir());
        assert!(harbor::seal::check_all(&p.app).await.unwrap().is_empty());
    }
    s.end().await;
}

/// Papers that cannot be looked after at one team hold up neither its own seals nor anything at another.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_goes_wrong_at_one_team_holds_up_nothing_else(pool: PgPool) {
    let s = Server::new(pool).await;
    let teams = ["tidewater", "saltmarsh"];
    for address in teams {
        s.team(address, "ada@example.com").await;
        age_the_log(&s, address).await;
    }
    let owner = owner_of(&s, "tidewater").await;
    sqlx::query("ALTER TABLE documents.forget_request RENAME TO not_there").execute(&owner).await.unwrap();
    assert!(s.app("tidewater").await.run(Job::Keep, None).await.is_err());
    s.teams.tidy_all().await.unwrap();
    for address in teams {
        let seals: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_seal").fetch_one(&s.app(address).await.pool).await.unwrap();
        assert!(seals > 0, "{address}");
    }
    assert!(s.app("tidewater").await.run(Job::Tidy, None).await.is_err(), "and it is still told");
    owner.close().await;
    s.end().await;
}

/// A copy is from before: what waited then has gone out since, and a machine that was taken away stays away.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_that_is_put_back_sends_nothing_twice_and_opens_no_door_again(pool: PgPool) {
    let s = Server::new(pool).await;
    s.team("tidewater", "ada@example.com").await;
    let p = place_in(s.app("tidewater").await).await;
    p.sends().await;
    p.made("/v1/webhooks", json!({ "name": "Books", "url": "https://books.invalid/hook", "events": ["person.created"] })).await;
    let ((stays, before), (gone, old)) = (machine(&p, "Left").await, machine(&p, "Right").await);
    happens(&p.app, p.ada).await;
    p.app.run(Job::Route, None).await.unwrap();
    assert_eq!(p.one::<String>("SELECT state FROM platform.webhook_delivery").await, "waiting", "nobody answers there");
    sqlx::query("UPDATE messages.message SET state = 'waiting', sent_at = NULL, due_at = now() WHERE kind = 'welcome'").execute(&p.app.pool).await.unwrap();
    s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&s, "tidewater").await.0[0].id.to_string();

    // Since then one machine was taken away, the other got a new key, and Ada asked to be left alone.
    let r = p.post(&format!("/v1/access/machines/{gone}/switch-off"), json!({ "reason": "Stolen" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let new = p.post(&format!("/v1/access/machines/{stays}/code"), json!({})).await;
    let paired = Client::new(&p.app).with("x-harbor-pair", new.body["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await;
    let now = paired.body["key"].as_str().unwrap().to_string();
    sqlx::query("INSERT INTO messages.address_stop (id, channel, address, why) VALUES ($1, 'email', 'ada@example.com', 'complained')")
        .bind(Uuid::now_v7())
        .execute(&p.app.pool)
        .await
        .unwrap();
    let Files::Folder(folder) = &s.main.files else { unreachable!() };
    let sent = || read_all(&folder.join("outbox")).len();
    let so_far = sent();

    let done = put_back(&s, "tidewater", &copy).await;
    assert_eq!((done.state.as_str(), &done.problem), ("done", &None));
    let p = Place { app: s.app("tidewater").await, ..p };
    assert_eq!((opens(&p, &now).await, opens(&p, &before).await, opens(&p, &old).await), (200, 401, 401));
    assert_eq!(p.one::<Option<String>>("SELECT switched_off_why FROM access.machine WHERE name = 'Right'").await.as_deref(), Some("Stolen"));
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.address_stop WHERE lifted_at IS NULL").await, 1);
    p.app.run(Job::Tidy, None).await.unwrap();
    p.app.run(Job::Route, None).await.unwrap();
    assert_eq!((p.one::<String>("SELECT state FROM platform.webhook_delivery").await, sent()), ("failed".into(), so_far));
    assert_eq!(p.one::<String>("SELECT state FROM messages.message WHERE kind = 'welcome'").await, "not_sent");
    s.end().await;
}

/// What it takes to charge a card, with the same ids in every team it is put in.
struct Same {
    club: Uuid,
    provider: Uuid,
    reader: Uuid,
    link: String,
    /// One for each question, since only one about a payer is open at a time.
    payers: [Uuid; 7],
    paid: Uuid,
    sent: Uuid,
}

impl Same {
    fn new() -> Self {
        let [club, provider, reader, paid, sent] = std::array::from_fn(|_| Uuid::now_v7());
        Self { club, provider, reader, link: auth::secret(), payers: std::array::from_fn(|_| Uuid::now_v7()), paid, sent }
    }

    async fn put_in(&self, pool: &PgPool, settings: &Value) {
        let run = async |sql: &str, ids: &[Uuid], word: &str| {
            let sql = ids.iter().enumerate().fold(sql.replace("$word", word), |sql, (n, id)| sql.replace(&format!("${}", n + 1), &format!("'{id}'")));
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone())).execute(pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
        };
        run(
            "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US')",
            &[self.club],
            "",
        )
        .await;
        run(
            "INSERT INTO billing.provider_account (id, club_id, provider, name, kinds, key_name, settings, state)
             VALUES ($1, $2, 'adyen', 'Cards', '{card,bank}', 'tidewater', '$word', 'on')",
            &[self.provider, self.club],
            &settings.to_string(),
        )
        .await;
        run(
            "INSERT INTO billing.terminal (id, club_id, provider_account_id, device, name) VALUES ($1, $2, $3, 'V400m-324688179', 'Front desk')",
            &[self.reader, self.club, self.provider],
            "",
        )
        .await;
        for (n, payer) in self.payers.iter().enumerate() {
            run(
                "INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ($1, 'Ada', 'Moss', '1980-02-03');
                 INSERT INTO billing.account (id, club_id, person_id, currency) VALUES ($1, $2, $1, 'USD');
                 INSERT INTO billing.payment_method (id, account_id, provider, token_ref, payer_ref, kind, label, is_default)
                 VALUES ($1, $1, 'adyen', 'TOK$word', 'SHOP$word', 'card', 'Visa', true)",
                &[*payer, self.club],
                &n.to_string(),
            )
            .await;
        }
        run(
            "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, actor, settled_at)
             VALUES ($1, $3, $4, $4, $6, 'card', 700, 700, 'USD', 'paid', 'staff', 'adyen', 'PSPOLD', '{}', now());
             INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor, created_at)
             VALUES ($2, $3, $5, $5, $6, 'card', 900, 'USD', 'sent', 'staff', 'adyen', '{}', now() - interval '1 hour')",
            &[self.paid, self.sent, self.club, self.payers[1], self.payers[2], self.provider],
            "",
        )
        .await;
        run(
            "INSERT INTO billing.method_link (id, account_id, kind, secret_hash, expires_at, made_by) VALUES ($1, $2, 'card', '$word', now() + interval '1 day', '{}')",
            &[Uuid::now_v7(), self.payers[3]],
            &auth::hash(&self.link),
        )
        .await;
    }

    /// What people ask that a provider would hear of.
    fn asks(&self) -> Vec<(&'static str, String, Value)> {
        let p = &self.payers;
        vec![
            ("POST", "/v1/payments".into(), json!({ "account_id": p[0], "amount_minor": 500, "how": "stored", "more_than_owed": true })),
            ("POST", format!("/v1/payments/{}/refunds", self.paid), json!({ "reason": "They asked" })),
            ("POST", format!("/v1/payments/{}/ask", self.sent), json!({})),
            ("POST", format!("/v1/payments/{}/cancel", self.sent), json!({})),
            ("POST", "/v1/method-links/open".into(), json!({ "secret": self.link, "agreed": harbor_core::paying::agree::VERSION })),
            ("POST", format!("/v1/billing/accounts/{}/methods", p[4]), json!({ "kind": "card" })),
            ("POST", format!("/v1/terminals/{}/payments", self.reader), json!({ "account_id": p[5], "amount_minor": 600, "more_than_owed": true })),
            ("POST", format!("/v1/clubs/{}/proving", self.club), json!({ "action": "start" })),
        ]
    }
}

/// What a stand-in for a provider was asked, by what it was.
fn times_asked(fake: &adyen_help::Fake) -> BTreeMap<&'static str, usize> {
    let b = fake.books.lock().unwrap();
    [
        ("charges", b.taken.len()),
        ("refunds", b.refunds.len()),
        ("cancels", b.cancels.len()),
        ("pages to store", b.sessions.len()),
        ("pages to pay", b.pages.len()),
        ("looks", b.looks.values().sum()),
        ("readers", b.terminal.len()),
    ]
    .into()
}

async fn ask_all(v: &mut Visitor, same: &Same) -> Vec<(String, u16, Value)> {
    let mut said = Vec::new();
    for (method, path, body) in same.asks() {
        v.extra = vec![("idempotency-key".into(), path.replace('/', "-"))];
        let r = v.send(method, &path, Some(body)).await;
        said.push((path, r.status.as_u16(), r.body));
    }
    v.extra.clear();
    said
}

/// Two teams with the same ids, and an account at a provider that answers. While no provider can be switched on for
/// a team, no question of a person and no regular work gets as far as the provider.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_asks_no_payment_provider_for_anything(pool: PgPool) {
    let s = Server::new(pool).await;
    let fake = adyen_help::Fake::start().await;
    let keys = json!({ "api_key": "test-key", "notice_secret": adyen_help::NOTICE_KEY });
    let settings = json!({ "merchant_account": adyen_help::ACCOUNT, "environment": "test", "per_second": 10_000, "test_host": fake.host, "test_keys": keys });
    let same = Same::new();
    for n in 0..7 {
        fake.holds(adyen_help::ACCOUNT, &format!("SHOP{n}"), &format!("TOK{n}"), "1001");
    }
    for (address, owner) in [("tidewater", "ada@example.com"), ("saltmarsh", "ben@example.com")] {
        let mut v = s.team(address, owner).await;
        let app = s.app(address).await;
        past_the_database(&s, address).await;
        same.put_in(&app.pool, &settings).await;
        for (path, status, body) in ask_all(v.at(address), &same).await {
            // The question itself was right.
            assert!(![400, 401, 404, 422, 500].contains(&status), "{address} {path}: {status} {body}");
        }
        for job in [Job::Tidy, Job::Follow] {
            app.run(job, None).await.unwrap();
        }
        assert!(times_asked(&fake).values().all(|n| *n == 0), "a provider was asked: {:?}", times_asked(&fake));
        let paid = adyen_help::item("AUTHORISATION", "PSPNEW", "", &same.sent.to_string(), 900, true, json!({}));
        let r = v
            .post(&format!("/v1/payments/notices/{}", same.provider), json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": paid }] }))
            .await;
        assert_eq!(r.status, 403, "{}", r.body);
        let took: Vec<String> = sqlx::query_scalar("SELECT id::text FROM billing.payment WHERE state = 'paid'").fetch_all(&app.pool).await.unwrap();
        assert_eq!(took, [same.paid.to_string()], "{address}");
    }
    assert!(s.main.files.list("payments").await.unwrap().is_empty(), "no question waits for whoever holds the keys");
    s.end().await;
}
