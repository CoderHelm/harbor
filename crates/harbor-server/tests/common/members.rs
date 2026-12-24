//! A club with members, apps and phones, for the tests of how members sign in.

use std::collections::HashMap;

use super::{Browser, Client, actor, app, folder, program};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use axum::body::Body;
use axum::http::{HeaderMap, Request};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as B64;
use harbor::app::{App, Job, router_with};
use harbor::developer::passwords::Old;
use harbor::developer::sample::Sample;
use harbor::imports;
use harbor::side::Side;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

pub use super::MEMBERS as HOME;
pub const SITE: &str = "https://www.example.com";
pub const BACK: &str = "https://www.example.com/account";
pub const VERIFIER: &str = "a-verifier-that-is-long-enough-for-the-rules-0001";

pub struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Value,
    pub text: String,
}

impl Reply {
    pub fn error(&self) -> &str {
        self.body["error"].as_str().or(self.body["type"].as_str()).unwrap_or_default()
    }
    /// What the app gets with the way back.
    pub fn answer(&self) -> HashMap<String, String> {
        assert_eq!(self.status, 303, "{}", self.text);
        let url = url::Url::parse(self.headers["location"].to_str().unwrap()).unwrap();
        url.query_pairs().into_owned().collect()
    }
}

/// A phone or a browser, with a key of its own.
pub struct Device {
    pub pair: EcdsaKeyPair,
}

impl Device {
    pub fn new() -> Self {
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
        Device { pair: EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap() }
    }
    pub fn half(&self, n: usize) -> String {
        B64.encode(&self.pair.public_key().as_ref()[1 + 32 * n..33 + 32 * n])
    }
    pub fn jwk(&self) -> Value {
        json!({ "kty": "EC", "crv": "P-256", "x": self.half(0), "y": self.half(1) })
    }
    pub fn print(&self) -> String {
        B64.encode(Sha256::digest(format!(r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#, self.half(0), self.half(1))))
    }
    pub fn sign(&self, head: &Value, claims: &Value) -> String {
        let text = format!("{}.{}", B64.encode(head.to_string()), B64.encode(claims.to_string()));
        let mark = self.pair.sign(&SystemRandom::new(), text.as_bytes()).unwrap();
        format!("{text}.{}", B64.encode(mark))
    }
    /// A good proof, with these claims in place of its own.
    pub fn proof(&self, method: &str, path: &str, with: Value) -> String {
        let mut claims = json!({ "jti": Uuid::new_v4(), "htm": method, "htu": format!("{HOME}{path}"), "iat": chrono::Utc::now().timestamp() });
        claims.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        self.sign(&json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": self.jwk() }), &claims)
    }
    pub fn for_token(&self, method: &str, path: &str, token: &str) -> String {
        self.proof(method, path, json!({ "ath": B64.encode(Sha256::digest(token)) }))
    }
}

/// One browser on Harbor's sign-in pages.
pub struct Page<'a> {
    pub w: &'a World,
    pub cookie: String,
    pub attempt: String,
    pub first: Reply,
}

impl Page<'_> {
    pub async fn post(&self, path: &str, fields: &[(&str, &str)]) -> Reply {
        let mut all = vec![("attempt", self.attempt.as_str())];
        all.extend_from_slice(fields);
        self.w.call("POST", path, &[("cookie", &self.cookie), ("user-agent", "iPhone Safari/605")], Some(&all)).await
    }
    pub async fn get(&self, path: &str) -> Reply {
        self.w.call("GET", path, &[("cookie", &self.cookie)], None).await
    }
    /// The code in the mail, when one was sent.
    pub async fn mailed(&self) -> Option<String> {
        program(&self.w.app).await.run(Job::MemberCode(self.attempt.parse().unwrap()), None).await.unwrap();
        let mail = String::from_utf8(self.w.app.files.get(&format!("mail/{}.txt", self.attempt)).await.unwrap()?).unwrap();
        Some(mail.split("Subject: ").nth(1).unwrap()[..9].replace(' ', ""))
    }
    pub async fn by_code(&self, email: &str) -> Reply {
        self.post("/v1/oauth/email", &[("email", email), ("by", "code")]).await;
        let code = self.mailed().await.expect("a code was sent");
        self.post("/v1/oauth/code", &[("code", &code)]).await
    }
}

pub struct World {
    pub app: App,
    pub key: String,
    pub id: Uuid,
    /// The system the club comes from, when a test has one.
    pub old: Option<Old>,
}

impl World {
    pub async fn new(pool: PgPool) -> World {
        let app = app(pool);
        let files = folder(&[("contacts", "id,person_id,kind,value,is_primary\nE1,P1,email,ada@example.com,true\nE2,P2,email,ada@example.com,true\n")]);
        let done = imports::run_folder(&app, &files, "x", false, &actor()).await.unwrap();
        assert_eq!(serde_json::to_value(&done).unwrap()["state"], "done");
        let app = super::members_can_sign_in(app).await;
        let mut w = World { app, key: String::new(), id: Uuid::nil(), old: None };
        (w.id, w.key) = w.site("Tidewater website").await;
        w
    }

    pub async fn site(&self, name: &str) -> (Uuid, String) {
        let all = ["profile", "bookings", "membership", "documents", "billing"];
        let made = self.staff().await.post("/v1/apps", json!({ "name": name, "origins": [SITE], "redirects": [BACK], "scopes": all })).await;
        assert_eq!(made.status, 201, "{}", made.body);
        // Most tests sign in from a server, which keeps no key of a device.
        self.run("UPDATE members.app SET needs_key = false").await;
        (made.body["id"].as_str().unwrap().parse().unwrap(), made.body["key"].as_str().unwrap().into())
    }

    pub async fn staff(&self) -> Browser {
        Browser::staff(&self.app, "ivy@example.com", &[]).await
    }

    pub async fn call(&self, method: &str, path: &str, headers: &[(&str, &str)], form: Option<&[(&str, &str)]>) -> Reply {
        let mut r = Request::builder().method(method).uri(path);
        for (n, v) in headers {
            r = r.header(*n, *v);
        }
        let r = match form {
            Some(fields) => r
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish())),
            None => r.body(Body::empty()),
        };
        let mut router = router_with(super::at_its_own(program(&self.app).await, path), std::sync::Arc::new(Sample::default()));
        if let Some(old) = &self.old {
            router = router.layer(axum::Extension(old.clone()));
        }
        let reply = router.oneshot(r.unwrap()).await.unwrap();
        let (parts, body) = reply.into_parts();
        let text = String::from_utf8_lossy(&body.collect().await.unwrap().to_bytes()).into_owned();
        Reply { status: parts.status.as_u16(), headers: parts.headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
    }

    /// Opens the sign-in page of the app.
    pub async fn open(&self, more: &[(&str, &str)]) -> Page<'_> {
        self.run("DELETE FROM members.rate").await;
        self.page(&self.way_in(more)).await
    }

    /// Where an app sends a member to sign in.
    pub fn way_in(&self, more: &[(&str, &str)]) -> String {
        let challenge = B64.encode(Sha256::digest(VERIFIER));
        let mut all = vec![
            ("response_type", "code"),
            ("client_id", self.key.as_str()),
            ("redirect_uri", BACK),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", "st&1"),
        ];
        all.extend_from_slice(more);
        format!("/v1/oauth/authorize?{}", url::form_urlencoded::Serializer::new(String::new()).extend_pairs(all).finish())
    }

    /// Opens a page that begins a sign-in.
    pub async fn page(&self, path: &str) -> Page<'_> {
        let first = self.call("GET", path, &[], None).await;
        assert!(first.headers.contains_key("set-cookie"), "{}: {}", first.status, first.text);
        let cookie = first.headers["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        let attempt = first.text.split("name=\"attempt\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        Page { w: self, cookie, attempt, first }
    }

    /// The way in up to the code the app gets, and all that came back with it.
    pub async fn code(&self, email: &str, more: &[(&str, &str)]) -> HashMap<String, String> {
        let page = self.open(more).await;
        let mut back = page.by_code(email).await;
        if back.status == 200 && back.text.contains("data-passkey=\"new\"") {
            back = page.post("/v1/oauth/go-on", &[]).await;
        }
        back.answer()
    }

    pub async fn token(&self, headers: &[(&str, &str)], fields: &[(&str, &str)]) -> Reply {
        let mut all = vec![("client_id", self.key.as_str())];
        all.extend_from_slice(fields);
        self.call("POST", "/v1/oauth/token", headers, Some(&all)).await
    }

    pub async fn trade(&self, headers: &[(&str, &str)], code: &str) -> Reply {
        self.token(headers, &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", BACK), ("code_verifier", VERIFIER)]).await
    }

    pub async fn refresh(&self, headers: &[(&str, &str)], tokens: &Value) -> Reply {
        self.token(headers, &[("grant_type", "refresh_token"), ("refresh_token", text(tokens, "refresh_token"))]).await
    }

    /// Signed in, with tokens tied to this device or to nothing.
    pub async fn sign_in(&self, email: &str, device: Option<&Device>) -> Value {
        let code = self.code(email, &[]).await["code"].clone();
        let proof = device.map(|d| d.proof("POST", "/v1/oauth/token", json!({})));
        let headers: Vec<_> = proof.iter().map(|p| ("dpop", p.as_str())).collect();
        let made = self.trade(&headers, &code).await;
        assert_eq!(made.status, 200, "{}", made.text);
        made.body
    }

    pub async fn nonce(&self, device: &Device) -> String {
        let r = self.token(&[("dpop", &device.proof("POST", "/v1/oauth/token", json!({})))], &[("grant_type", "x")]).await;
        r.headers["dpop-nonce"].to_str().unwrap().into()
    }

    pub async fn fresh(&self, device: &Device) -> String {
        device.proof("POST", "/v1/oauth/token", json!({ "nonce": self.nonce(device).await }))
    }

    pub async fn me(&self, scheme: &str, tokens: &Value, proof: Option<&str>) -> Reply {
        let sent = format!("{scheme} {}", text(tokens, "access_token"));
        let mut headers = vec![("authorization", sent.as_str())];
        headers.extend(proof.map(|p| ("dpop", p)));
        self.call("GET", "/v1/me", &headers, None).await
    }

    pub async fn run(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.app.pool).await.unwrap();
    }

    pub async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.app.pool).await.unwrap()
    }
}

/// Asks every route for members, with every method, and holds each answer against that of an address Harbor does not have.
pub async fn there_is_no_sign_in(app: &App, headers: &[(&str, &str)]) {
    let pages = ["email", "code", "person", "password", "passkey", "passkey/ask", "go-on", "provider", "back", "my-sign-in", "my-sign-in/ask", "not-me"];
    let mut paths: Vec<String> = pages.iter().map(|p| format!("/v1/oauth/{p}")).collect();
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let described = spec["paths"].as_object().unwrap().keys().filter(|p| harbor::developer::open::is_for_members(p));
    paths.extend(described.map(|p| p.replace("{id}", "0190a000-0000-7000-8000-000000000000")));
    assert!(paths.len() > 30 && paths.iter().any(|p| p == "/v1/me") && paths.iter().any(|p| p.starts_with("/.well-known/")), "{paths:?}");
    for side in [Side::Staff, Side::Members] {
        let here = App { side, ..app.clone() };
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
            let ask = async |path: &str| {
                let all = headers.iter().fold(Client::new(&here), |c, (name, value)| c.with(name, value));
                all.send_here(method, path, (method != "GET").then(|| json!({}))).await
            };
            for path in &paths {
                let nobodys = if path.starts_with("/v1/") { "/v1/nothing-here" } else { "/.well-known/nothing-here" };
                let (one, other) = (ask(path).await, ask(nobodys).await);
                assert_eq!((one.status, one.headers, one.bytes), (other.status, other.headers, other.bytes), "{method} {path} with {headers:?} for {side:?}");
            }
        }
    }
}

pub fn text<'a>(tokens: &'a Value, name: &str) -> &'a str {
    tokens[name].as_str().unwrap()
}
