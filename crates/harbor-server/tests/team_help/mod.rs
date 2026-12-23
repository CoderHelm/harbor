//! A server with many teams, somebody who visits it with a browser, and what it takes to charge a card in a team.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, header};
use harbor::app::App;
use harbor::auth;
use harbor::files::Files;
use harbor::hosted::front::Address;
use harbor::hosted::teams::address::Base;
use harbor::hosted::teams::front::{self, Hostname};
use harbor::hosted::teams::operator::{Ask, Told};
use harbor::hosted::teams::{self, Found, Login, Parts, Team, Teams};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use crate::adyen_help;
use crate::common::{self, Reply};

pub const BASE: &str = "app.example.com";
pub const TERMS: &str = "https://example.com/terms";
pub const SECRET: &str = "the secret of this server";

pub struct Server {
    pub main: App,
    pub teams: Arc<Teams>,
    pub routes: Router,
}

impl Server {
    pub async fn new(pool: PgPool) -> Self {
        Self::of(common::app(pool)).await
    }

    pub async fn of(main: App) -> Self {
        Self::with(main, true).await
    }

    pub async fn with(main: App, sign_up: bool) -> Self {
        Self::made(main, sign_up, None).await
    }

    /// One that lets teams try payments out, with the keys in this folder.
    pub async fn that_tries_payments(pool: PgPool, keys: PathBuf) -> Self {
        Self::made(common::app(pool), true, Some(keys)).await
    }

    async fn made(main: App, sign_up: bool, payment_keys: Option<PathBuf>) -> Self {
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
            try_payments: payment_keys.is_some(),
            payment_keys,
            main: main.clone(),
        };
        let teams = Teams::new(parts);
        teams.keep().await.unwrap();
        Self { main, routes: front::router(teams.clone()), teams }
    }

    /// Makes a team the way a person does, and goes in as its owner.
    pub async fn team(&self, address: &str, owner: &str) -> Visitor {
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

    pub fn visitor(&self) -> Visitor {
        Visitor {
            routes: self.routes.clone(),
            files: self.main.files.clone(),
            host: BASE.into(),
            from: "192.0.2.1".into(),
            jars: HashMap::new(),
            extra: vec![],
        }
    }

    pub async fn found(&self, address: &str) -> Arc<Team> {
        match self.teams.at(&format!("{address}.{BASE}")).await.unwrap() {
            Found::Team(team) => team,
            _ => panic!("{address} is not open"),
        }
    }

    /// Harbor for one team, as its requests get it.
    pub async fn app(&self, address: &str) -> App {
        self.teams.app(self.found(address).await).await.unwrap()
    }

    /// Users and databases belong to the whole server, so they are taken away again.
    pub async fn end(self) {
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.team_database").fetch_all(&self.main.pool).await.unwrap();
        for name in names {
            for sql in [format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"), format!("DROP ROLE IF EXISTS {name}")] {
                sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&self.main.pool).await.unwrap();
            }
        }
    }
}

/// A browser: cookies stay with the host that set them.
pub struct Visitor {
    pub routes: Router,
    pub files: Files,
    pub host: String,
    pub from: String,
    pub jars: HashMap<String, BTreeMap<String, String>>,
    pub extra: Vec<(String, String)>,
}

impl Visitor {
    pub fn at(&mut self, host: &str) -> &mut Self {
        self.host = if host.contains('.') { host.into() } else { format!("{host}.{BASE}") };
        self
    }

    /// With a key of its own, unless one was given.
    pub async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let given = method == "GET" || self.extra.iter().any(|(n, _)| n == "idempotency-key");
        if !given {
            self.extra.push(("idempotency-key".into(), Uuid::now_v7().to_string()));
        }
        let r = self.send_bytes(method, path, body.map_or(vec![], |b| b.to_string().into_bytes())).await;
        if !given {
            self.extra.pop();
        }
        r
    }

    pub async fn send_bytes(&mut self, method: &str, path: &str, body: Vec<u8>) -> Reply {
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
    pub async fn get(&mut self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }
    pub async fn post(&mut self, path: &str, body: Value) -> Reply {
        self.send("POST", path, Some(body)).await
    }

    /// The full names in the list of people, as asked for.
    pub async fn people(&mut self, ask: &str) -> Vec<String> {
        let r = self.get(&format!("/v1/people{ask}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body["people"].as_array().unwrap().iter().map(|p| format!("{} {}", p["first_name"].as_str().unwrap(), p["last_name"].as_str().unwrap())).collect()
    }

    /// Asks for a link at the front door and opens the one that is mailed.
    pub async fn prove(&mut self, email: &str) {
        let r = self.at(BASE).post("/v1/hosting/links", json!({ "email": email })).await;
        assert_eq!(r.status, 202, "{}", r.body);
        let token =
            mails(&self.files, &email.trim().to_lowercase()).await.last().unwrap().split_once("/#").unwrap().1.split_whitespace().next().unwrap().to_string();
        assert_eq!(self.post("/v1/hosting/session", json!({ "token": token })).await.status, 204);
        assert_eq!(self.post("/v1/hosting/session", json!({ "token": token })).await.status, 401, "a link works once");
    }

    /// Follows the way in that the front door gives.
    pub async fn go_in(&mut self, id: &str) -> String {
        let r = self.at(BASE).post(&format!("/v1/hosting/teams/{id}/enter"), json!({})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let url = r.body["url"].as_str().unwrap().to_string();
        if let Some((page, token)) = url.split_once("/sign-in#") {
            self.at(page.strip_prefix("https://").unwrap());
            assert_eq!(self.post("/v1/session", json!({ "token": token })).await.status, 204);
        }
        url
    }

    pub fn cookies_of(&self, address: &str) -> BTreeMap<String, String> {
        self.jars[&format!("{address}.{BASE}")].clone()
    }
}

/// What was mailed to somebody, oldest first.
pub async fn mails(files: &Files, to: &str) -> Vec<String> {
    let Files::Folder(folder) = files else { panic!("tests keep files in a folder") };
    let mut all: Vec<_> = std::fs::read_dir(folder.join("mail/requests")).map(|d| d.map(|e| e.unwrap().path()).collect()).unwrap_or_default();
    all.sort();
    all.iter()
        .map(|p| serde_json::from_slice::<Value>(&std::fs::read(p).unwrap()).unwrap())
        .filter(|m| m["to"] == to)
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect()
}

pub async fn owner_of(s: &Server, address: &str) -> PgPool {
    let (name,): (String,) = sqlx::query_as("SELECT database FROM platform.team WHERE address = $1").bind(address).fetch_one(&s.main.pool).await.unwrap();
    PgPoolOptions::new().max_connections(1).connect_with(s.main.pool.connect_options().as_ref().clone().database(&name)).await.unwrap()
}

/// Lets a real provider into the database of a team, to try what the program does then.
pub async fn past_the_database(s: &Server, address: &str) {
    let owner = owner_of(s, address).await;
    sqlx::raw_sql("ALTER TABLE billing.provider_account DISABLE TRIGGER closed_to_teams; ALTER TABLE billing.provider_account DISABLE TRIGGER needs_a_claim")
        .execute(&owner)
        .await
        .unwrap();
    owner.close().await;
}

pub async fn copies_of(s: &Server, team: &str) -> (Vec<teams::copies::Copied>, Vec<teams::copies::Restored>) {
    let Told::Copies { copies, restores } = s.teams.operate(Ask::Copies { team: team.into() }).await.unwrap() else { panic!() };
    (copies, restores)
}

pub async fn put_back(s: &Server, team: &str, from: &str) -> teams::copies::Restored {
    s.teams.operate(Ask::Restore { team: team.into(), by: "Robin".into(), from: from.into() }).await.unwrap();
    s.teams.copy_all(None).await.unwrap();
    copies_of(s, team).await.1.into_iter().find(|r| !r.practice).unwrap()
}

/// Takes away what refuses every provider of a team, and leaves the rest.
pub async fn may_have_providers(s: &Server, address: &str) {
    let owner = owner_of(s, address).await;
    sqlx::query("ALTER TABLE billing.provider_account DISABLE TRIGGER closed_to_teams").execute(&owner).await.unwrap();
    owner.close().await;
}

/// Signs somebody in again who has been in before.
pub async fn back_in(s: &Server, v: &mut Visitor, team: &str, email: &str) {
    let (token, _) = auth::sign_in_link(&s.app(team).await.pool, email, "Ada Moss").await.unwrap();
    assert_eq!(v.at(team).post("/v1/session", json!({ "token": token })).await.status, 204);
}

/// What it takes to charge a card, with the same ids in every team it is put in.
pub struct Same {
    pub club: Uuid,
    pub provider: Uuid,
    pub reader: Uuid,
    pub link: String,
    /// One for each question, since only one about a payer is open at a time.
    pub payers: [Uuid; 7],
    pub paid: Uuid,
    pub sent: Uuid,
}

impl Same {
    pub fn new() -> Self {
        let [club, provider, reader, paid, sent] = std::array::from_fn(|_| Uuid::now_v7());
        Self { club, provider, reader, link: auth::secret(), payers: std::array::from_fn(|_| Uuid::now_v7()), paid, sent }
    }

    pub async fn put_in(&self, pool: &PgPool, kind: &str, state: &str, settings: &Value) {
        let run = async |sql: &str, ids: &[Uuid], word: &str| {
            let sql = ids.iter().enumerate().fold(sql.replace("$word", word).replace("$kind", kind).replace("$state", state), |sql, (n, id)| {
                sql.replace(&format!("${}", n + 1), &format!("'{id}'"))
            });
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
             VALUES ($1, $2, '$kind', 'Cards', '{card,bank}', 'tidewater', '$word', '$state')",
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
                 VALUES ($1, $1, '$kind', 'TOK$word', 'SHOP$word', 'card', 'Visa', true)",
                &[*payer, self.club],
                &n.to_string(),
            )
            .await;
        }
        run(
            "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, actor, settled_at)
             VALUES ($1, $3, $4, $4, $6, 'card', 700, 700, 'USD', 'paid', 'staff', '$kind', 'PSPOLD', '{}', now());
             INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor, created_at)
             VALUES ($2, $3, $5, $5, $6, 'card', 900, 'USD', 'sent', 'staff', '$kind', '{}', now() - interval '1 hour')",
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
    pub fn asks(&self) -> Vec<(&'static str, String, Value)> {
        let p = &self.payers;
        vec![
            ("POST", "/v1/payments".into(), json!({ "account_id": p[0], "amount_minor": 500, "how": "stored", "more_than_owed": true, "again": true })),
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
pub fn asked(fake: &adyen_help::Fake) -> BTreeMap<&'static str, usize> {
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

pub async fn ask_all(v: &mut Visitor, same: &Same) -> Vec<(String, u16, Value)> {
    let mut said = Vec::new();
    for (method, path, body) in same.asks() {
        v.extra = vec![("idempotency-key".into(), path.replace('/', "-"))];
        let r = v.send(method, &path, Some(body)).await;
        said.push((path, r.status.as_u16(), r.body));
    }
    v.extra.clear();
    said
}
