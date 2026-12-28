//! An OpenID provider that runs inside the test, and does whatever the test tells it to.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Browser, Reply};
use harbor::app::App;
use harbor::directory::{Accounts, Directory, Keep, Kept};
use harbor::signin::{Install, PasswordPage};

pub const HOME: &str = "https://harbor.example.com";
pub const CLIENT: &str = "harbor-client";
pub const SECRET: &str = "a secret & more";

#[derive(Default)]
pub struct Says {
    /// What goes in the next tokens, over what is there by default.
    pub claims: Value,
    /// A code to the nonce and the challenge it was made with.
    pub codes: HashMap<String, (String, String)>,
    pub used: HashSet<String>,
    pub passes: HashSet<String>,
    /// The person was removed from the directory.
    pub gone: bool,
    pub down: bool,
    /// How long it thinks before it answers.
    pub slow: std::time::Duration,
    /// Signs with a key it does not publish.
    pub forged: bool,
    /// Signs with the client secret.
    pub shared_secret: bool,
    pub no_pass: bool,
    pub asked: usize,
}

#[derive(Clone)]
pub struct Provider {
    pub issuer: String,
    pub says: Arc<Mutex<Says>>,
    key: Arc<(Vec<u8>, Value)>,
    other: Arc<(Vec<u8>, Value)>,
}

fn key() -> (Vec<u8>, Value) {
    let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, made.as_ref()).unwrap();
    let point = pair.public_key().as_ref();
    let part = |r: std::ops::Range<usize>| BASE64_URL_SAFE_NO_PAD.encode(&point[r]);
    (made.as_ref().to_vec(), json!({ "kty": "EC", "crv": "P-256", "use": "sig", "alg": "ES256", "kid": "k1", "x": part(1..33), "y": part(33..65) }))
}

impl Provider {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let it = Self { issuer: format!("http://{}", listener.local_addr().unwrap()), says: Arc::default(), key: Arc::new(key()), other: Arc::new(key()) };
        let routes =
            Router::new().route("/.well-known/openid-configuration", get(about)).route("/keys", get(keys)).route("/token", post(token)).with_state(it.clone());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        it
    }

    pub fn person(&self, claims: Value) {
        self.says.lock().unwrap().claims = claims;
    }

    /// What a browser does at the sign-in page: comes back with the state and a code.
    pub fn visit(&self, url: &str) -> (String, String) {
        let url = url::Url::parse(url).unwrap();
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!((q["response_type"].as_str(), q["client_id"].as_str(), q["code_challenge_method"].as_str()), ("code", CLIENT, "S256"));
        assert!(q["state"].len() >= 43 && q["nonce"].len() >= 43 && q["state"] != q["nonce"]);
        let code = uuid::Uuid::new_v4().to_string();
        self.says.lock().unwrap().codes.insert(code.clone(), (q["nonce"].clone(), q["code_challenge"].clone()));
        (q["state"].clone(), code)
    }
}

async fn keys(State(p): State<Provider>) -> (StatusCode, Json<Value>) {
    if p.says.lock().unwrap().down {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
    }
    (StatusCode::OK, Json(json!({ "keys": [{ "kty": "new-kind", "kid": "k0" }, p.key.1] })))
}

async fn about(State(p): State<Provider>) -> Json<Value> {
    Json(json!({
        "issuer": p.issuer, "authorization_endpoint": format!("{}/authorize", p.issuer), "token_endpoint": format!("{}/token", p.issuer),
        "jwks_uri": format!("{}/keys", p.issuer), "scopes_supported": ["openid", "email", "profile", "groups", "offline_access"],
    }))
}

async fn token(State(p): State<Provider>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> (StatusCode, Json<Value>) {
    let no = |error: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": error, "error_description": "AADSTS70000: private words about grace" })));
    let slow = p.says.lock().unwrap().slow;
    tokio::time::sleep(slow).await;
    let mut says = p.says.lock().unwrap();
    says.asked += 1;
    if says.down {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
    }
    let coded = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let expected = format!("Basic {}", BASE64_STANDARD.encode(format!("{}:{}", coded(CLIENT), coded(SECRET))));
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&expected) {
        return no("invalid_client");
    }
    let mut nonce = None;
    match f["grant_type"].as_str() {
        "authorization_code" => {
            let code = &f["code"];
            let Some((n, challenge)) = says.codes.get(code).cloned() else { return no("invalid_grant") };
            if !says.used.insert(code.clone()) || BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(f["code_verifier"].as_bytes())) != challenge {
                return no("invalid_grant");
            }
            nonce = Some(n);
        }
        // A pass works once, as it does with careful providers.
        _ => {
            if says.gone || !says.passes.remove(&f["refresh_token"]) {
                return no("invalid_grant");
            }
        }
    }
    let now = chrono::Utc::now().timestamp();
    let mut claims = json!({
        "iss": p.issuer, "aud": CLIENT, "sub": "u-grace", "iat": now, "exp": now + 300, "auth_time": now, "email": "grace@tidewater.example.com",
        "email_verified": true, "name": "Grace Lin", "groups": ["club-desk"], "amr": ["pwd", "mfa"],
    });
    if let Some(n) = nonce {
        claims["nonce"] = json!(n);
    }
    for (name, value) in says.claims.as_object().into_iter().flatten() {
        claims[name] = value.clone();
    }
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("k1".into());
    let signed = if says.shared_secret {
        header.alg = Algorithm::HS256;
        jsonwebtoken::encode(&header, &claims, &EncodingKey::from_secret(SECRET.as_bytes()).unwrap())
    } else {
        jsonwebtoken::encode(&header, &claims, &EncodingKey::from_ec_der(if says.forged { &p.other.0 } else { &p.key.0 }))
    };
    let mut reply = json!({ "id_token": signed.unwrap(), "access_token": "a", "token_type": "Bearer" });
    if !says.no_pass {
        let pass = uuid::Uuid::new_v4().to_string();
        says.passes.insert(pass.clone());
        reply["refresh_token"] = json!(pass);
    }
    (StatusCode::OK, Json(reply))
}

/// Goes to the sign-in page and comes back.
pub async fn trip(b: &Browser, p: &Provider, purpose: &str, way: Option<&str>) -> Reply {
    let begun = b.post("/v1/session/begin", json!({ "purpose": purpose, "way": way, "address": HOME })).await;
    assert_eq!(begun.status, 200, "{}", begun.body);
    let (state, code) = p.visit(begun.body["url"].as_str().unwrap());
    b.post("/v1/session/return", json!({ "state": state, "code": code })).await
}

/// The same install as on AWS, where people have password accounts and links do not work.
#[allow(irrefutable_let_patterns)]
pub fn with_passwords(mut app: App, p: &Provider) -> App {
    let page = PasswordPage {
        authorize_url: format!("{}/authorize", p.issuer),
        sign_out_url: format!("{HOME}/out"),
        add_passkey_url: format!("{HOME}/passkey"),
        client_id: CLIENT.into(),
    };
    let harbor::files::Files::Folder(folder) = &app.files else { panic!() };
    let kept = Kept {
        kind: "password".into(),
        issuer: p.issuer.clone(),
        client_id: CLIENT.into(),
        authorize_url: page.authorize_url.clone(),
        token_url: format!("{}/token", p.issuer),
        keys_url: format!("{}/keys", p.issuer),
        person_url: None,
        in_form: false,
        secret: Some(SECRET.into()),
    };
    app.directory = Some(Arc::new(Directory::new(Keep::Folder(folder.join("secrets")), Accounts::None, Some(kept), true).unwrap()));
    app.sign_in = Arc::new(Install { password: Some(page), links: false, first_admin: Some("Grace@Tidewater.example.com".into()) });
    app
}
