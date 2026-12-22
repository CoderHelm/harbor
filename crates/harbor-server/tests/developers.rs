//! What another website, and a member signed in on it, can and cannot do. The people are:
//! Ada and Cal, partners. Ben and Fay, Ada's young children, Fay only to look at. Gus, Ada's
//! grown son. Dee, whose tie to Ada has ended. Eve, who has nothing to do with any of them, and Fin, a child of Eve.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use common::{actor, app, folder, with_key};
use harbor::app::{App, Job, router_with};
use harbor::developer::parts::{NotYet, Shared};
use harbor::developer::sample::Sample;
use harbor::{auth, imports};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const SITE: &str = "https://www.example.com";
const BACK: &str = "https://www.example.com/account?from=harbor";
const VERIFIER: &str = "a-verifier-that-is-long-enough-for-the-rules-0001";
/// Words only staff may read. No answer to a member or a website may hold one.
const SECRETS: &[&str] =
    &["Allergic to penicillin", "SECRET NOTE", "tok_secret", "payer_secret", "Zebedee", "eve@example.com", "OLD-CARD-77", "gus@example.com"];

struct World {
    app: App,
    parts: Shared,
    club: Uuid,
    key: String,
    id: Uuid,
}

struct Reply {
    status: u16,
    headers: HeaderMap,
    body: Value,
    text: String,
}

impl World {
    async fn new(pool: PgPool) -> World {
        let app = app(pool);
        let (young, look, grown) = ("2016-05-06", "2015-05-06", "2000-01-02");
        let people = format!(
            "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,{young}\nP3,Cal,Moss,1981-02-03\nP4,Dee,Moss,{young}\nP5,Eve,Zebedee,1970-01-01\nP6,Fin,Zebedee,{young}\nP7,Gus,Moss,{grown}\nP8,Fay,Moss,{look}\n"
        );
        let files = folder(&[
            ("people", &people),
            (
                "contacts",
                "id,person_id,kind,value,line1,city,country,is_primary\nK1,P1,email,Ada@Example.com,,,,true\nK2,P5,email,eve@example.com,,,,true\nK3,P2,email,ben@example.com,,,,true\nK4,P7,email,gus@example.com,,,,true\nK5,P1,phone,+1 212 555 0142,,,,true\nK6,P1,address,,1 Quay Road,Tidewater,US,true\n",
            ),
            (
                "relationships",
                "id,from_person_id,to_person_id,kind,rights,starts_on,ends_on\nR1,P1,P2,guardian,,,\nR2,P1,P3,partner,book_for pay_for view sign_for,,\nR3,P1,P4,guardian,,,2020-01-01\nR4,P5,P6,guardian,,,\nR5,P1,P7,guardian,,,\nR6,P1,P8,guardian,view,,\nR7,P3,P4,guardian,,,\n",
            ),
            (
                "plans",
                "id,name,description,billing_cadence,commitment_months,notice_days,people_covered\nL1,Family,Everybody,monthly,12,30,5\nL2,One Club,,monthly,,30,1\n",
            ),
            (
                "memberships",
                "id,plan_id,club_id,payer_person_id,state,starts_on,ends_on,commitment_ends_on,billed_through,amount,currency\nM1,L1,C1,P1,active,2024-01-01,,,,289.00,USD\nM2,L2,C1,P5,active,2024-01-01,,,,777.00,USD\nM3,L2,C1,P5,active,2024-01-01,,,,129.00,USD\n",
            ),
            ("membership_people", "id,membership_id,person_id,role\nX1,M1,P1,holder\nX2,M1,P2,covered\nX3,M1,P3,covered\nX4,M2,P5,holder\nX5,M3,P3,holder\n"),
            (
                "payment_methods",
                "id,payer_person_id,club_id,provider,token_ref,payer_ref,kind,label,expires_on,is_default\nT1,P1,C1,demo,tok_secret_1,payer_secret_1,card,Visa ending 4242,2031-01-31,true\nT2,P5,C1,demo,tok_secret_2,payer_secret_2,card,Visa ending 9999,,true\n",
            ),
            ("balances", "id,person_id,club_id,amount,currency,as_of\nB1,P1,C1,12.50,USD,2030-01-01\nB2,P5,C1,88.00,USD,2030-01-01\n"),
            (
                "notes",
                "id,person_id,body,author,written_at\nN1,P1,SECRET NOTE about Ada,Desk,2024-01-01T10:00:00Z\nN2,P2,Allergic to penicillin,Desk,2024-01-01T10:00:00Z\n",
            ),
            ("old_ids", "id,person_id,system,value\nO1,P1,card,OLD-CARD-77\n"),
        ]);
        let done = imports::run_folder(&app, &files, "x", false, &actor()).await.unwrap();
        assert_eq!(serde_json::to_value(&done).unwrap()["state"], "done", "{}", serde_json::to_value(&done).unwrap());
        let club = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&app.pool).await.unwrap();
        let mut world = World { app, parts: Arc::new(Sample::default()), club, key: String::new(), id: Uuid::nil() };
        (world.id, world.key) = world.site(json!({ "may_join": true })).await;
        world
    }

    /// Registers an app, with these fields in place of the usual ones.
    async fn site(&self, with: Value) -> (Uuid, String) {
        let mut body = json!({ "name": "Tidewater website", "origins": [SITE], "redirects": [BACK], "scopes": ["profile", "bookings", "membership", "documents", "billing"] });
        body.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        let staff = with_key(&self.app, &["settings.manage"]).await;
        let made = staff.send("POST", "/v1/apps", Some(body)).await;
        assert_eq!(made.status, 201, "{}", made.body);
        (made.body["id"].as_str().unwrap().parse().unwrap(), made.body["key"].as_str().unwrap().into())
    }

    async fn call(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<(&str, String)>) -> Reply {
        let mut r = Request::builder().method(method).uri(path);
        for (n, v) in headers {
            r = r.header(*n, *v);
        }
        let r = match body {
            Some((kind, text)) => r.header("content-type", kind).body(Body::from(text)),
            None => r.body(Body::empty()),
        };
        let reply = router_with(self.app.clone(), self.parts.clone()).oneshot(r.unwrap()).await.unwrap();
        let (parts, body) = reply.into_parts();
        let text = String::from_utf8_lossy(&body.collect().await.unwrap().to_bytes()).into_owned();
        Reply { status: parts.status.as_u16(), headers: parts.headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
    }

    async fn public(&self, path: &str) -> Reply {
        self.call("GET", path, &[("x-harbor-key", &self.key), ("origin", SITE)], None).await
    }

    async fn form(&self, path: &str, headers: &[(&str, &str)], fields: &[(&str, &str)]) -> Reply {
        let text = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        self.call("POST", path, headers, Some(("application/x-www-form-urlencoded", text))).await
    }

    fn address(&self, with: &[(&str, &str)]) -> String {
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER));
        let mut all = vec![
            ("response_type", "code"),
            ("client_id", &self.key),
            ("redirect_uri", BACK),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", "st&1"),
        ];
        for (name, value) in with {
            all.retain(|a| a.0 != *name);
            if !value.is_empty() {
                all.push((name, value));
            }
        }
        format!("/v1/oauth/authorize?{}", url::form_urlencoded::Serializer::new(String::new()).extend_pairs(all).finish())
    }

    /// Opens the page and sends an email from it. Gives back the cookie, the attempt and the next page.
    async fn ask_code(&self, email: &str, with: &[(&str, &str)]) -> (String, String, Reply) {
        let page = self.call("GET", &self.address(with), &[], None).await;
        assert_eq!(page.status, 200, "{}", page.text);
        let cookie = page.headers["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        let attempt = page.text.split("name=\"attempt\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        let next = self.form("/v1/oauth/email", &[("cookie", &cookie)], &[("attempt", &attempt), ("email", email)]).await;
        self.app.run(Job::MemberCode(attempt.parse().unwrap()), None).await.unwrap();
        (cookie, attempt, next)
    }

    /// The code in the email, if one was sent.
    async fn code(&self, attempt: &str) -> Option<String> {
        let mail = String::from_utf8(self.app.files.get(&format!("mail/{attempt}.txt")).await.unwrap()?).unwrap();
        Some(mail.split("Subject: ").nth(1).unwrap()[..9].replace(' ', ""))
    }

    /// The whole way in, to what the app gets.
    async fn sign_in(&self, email: &str, with: &[(&str, &str)]) -> Value {
        let (cookie, attempt, _) = self.ask_code(email, with).await;
        let code = self.code(&attempt).await.unwrap();
        let back = self.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await;
        self.trade(&back).await.body
    }

    /// The same, for one of several people who share the email.
    async fn sign_in_as(&self, email: &str, person: Uuid) -> Value {
        sqlx::query("DELETE FROM members.rate").execute(&self.app.pool).await.unwrap();
        let (cookie, attempt, _) = self.ask_code(email, &[]).await;
        let (code, person) = (self.code(&attempt).await.unwrap(), person.to_string());
        self.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await;
        let back = self.form("/v1/oauth/person", &[("cookie", &cookie)], &[("attempt", &attempt), ("person", &person)]).await;
        self.trade(&back).await.body
    }

    async fn trade(&self, back: &Reply) -> Reply {
        let code = came_back(back).0;
        self.token(&[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", BACK), ("code_verifier", VERIFIER)]).await
    }

    async fn token(&self, fields: &[(&str, &str)]) -> Reply {
        let mut all = vec![("client_id", self.key.as_str())];
        all.extend_from_slice(fields);
        self.form("/v1/oauth/token", &[("origin", SITE)], &all).await
    }

    async fn refresh(&self, token: &Value) -> Reply {
        self.token(&[("grant_type", "refresh_token"), ("refresh_token", token["refresh_token"].as_str().unwrap())]).await
    }

    async fn me(&self, token: &Value, method: &str, path: &str, body: Option<Value>) -> Reply {
        let bearer = format!("Bearer {}", token["access_token"].as_str().unwrap());
        self.call(method, path, &[("authorization", &bearer), ("origin", SITE)], body.map(|b| ("application/json", b.to_string()))).await
    }

    async fn person(&self, first: &str) -> Uuid {
        sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = $1").bind(first).fetch_one(&self.app.pool).await.unwrap()
    }

    /// The first class ahead that is in this state.
    async fn class(&self, state: &str) -> String {
        let day = common::day() + chrono::Days::new(1);
        let all = self.public(&format!("/v1/public/schedule?club_id={}&from={day}", self.club)).await.body;
        all["classes"].as_array().unwrap().iter().find(|c| c["state"] == state).unwrap()["id"].as_str().unwrap().into()
    }
}

/// The code and state on the way back to the app.
fn came_back(r: &Reply) -> (String, String) {
    assert_eq!(r.status, 303, "{}", r.text);
    let to = r.headers["location"].to_str().unwrap();
    assert!(to.starts_with(&format!("{BACK}&")), "{to}");
    let url = url::Url::parse(to).unwrap();
    let get = |n: &str| url.query_pairs().find(|p| p.0 == n).map(|p| p.1.into_owned()).unwrap_or_default();
    (get("code"), get("state"))
}

/// Every route of the API, with ids filled in.
fn routes() -> Vec<(String, String)> {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut all = Vec::new();
    for (path, item) in spec["paths"].as_object().unwrap() {
        let mut whole = path.clone();
        while let (Some(a), Some(b)) = (whole.find('{'), whole.find('}')) {
            whole.replace_range(a..=b, "0190a000-0000-7000-8000-000000000000");
        }
        for method in item.as_object().unwrap().keys().filter(|k| ["get", "post", "put", "patch", "delete"].contains(&k.as_str())) {
            all.push((method.to_uppercase(), whole.clone()));
        }
    }
    all
}

// ------------------------------------------------------------- who reaches what

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_token_reaches_no_staff_route(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let token = ada["access_token"].as_str().unwrap();
    let (bearer, mut tried) = (format!("Bearer {token}"), 0);
    let session = format!("harbor={token}; __Host-harbor={token}");
    for (method, path) in routes() {
        let theirs = path.starts_with("/v1/oauth/") || path == "/v1/me" || path.starts_with("/v1/me/");
        let open = matches!((method.as_str(), path.as_str()), ("GET", "/v1/health" | "/v1/session/options") | ("POST", "/v1/session"));
        if theirs || open {
            continue;
        }
        for headers in [&[("authorization", bearer.as_str())][..], &[("x-api-key", token)], &[("cookie", &session), ("x-harbor-request", "1")]] {
            let r = w.call(&method, &path, headers, Some(("application/json", "{}".into()))).await;
            assert_eq!(r.status, 401, "{method} {path} with {headers:?}: {}", r.text);
            tried += 1;
        }
    }
    assert!(tried > 60, "{tried}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_but_a_members_own_token_opens_their_things(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = auth::create_key(&w.app.pool, "all", &auth::PERMISSIONS.iter().map(|p| p.to_string()).collect::<Vec<_>>()).await.unwrap();
    let ada = w.sign_in("ada@example.com", &[]).await;
    let (key, refresh) = (format!("Bearer {}", w.key), format!("Bearer {}", ada["refresh_token"].as_str().unwrap()));
    let staff_bearer = format!("Bearer {staff}");
    let mut tried = 0;
    for (method, path) in routes().into_iter().filter(|r| r.1 == "/v1/me" || r.1.starts_with("/v1/me/")) {
        for headers in [
            &[][..],
            &[("x-api-key", staff.as_str())],
            &[("authorization", staff_bearer.as_str())],
            &[("x-harbor-key", w.key.as_str())],
            &[("authorization", key.as_str())],
            // The refresh token is for getting tokens and nothing else.
            &[("authorization", refresh.as_str())],
        ] {
            let r = w.call(&method, &path, headers, Some(("application/json", "{}".into()))).await;
            assert_eq!(r.status, 401, "{method} {path} with {headers:?}: {}", r.text);
            tried += 1;
        }
    }
    assert!(tried > 90, "{tried}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_publishable_key_opens_only_what_is_public(pool: PgPool) {
    let w = World::new(pool).await;
    for (method, path) in routes() {
        if path.starts_with("/v1/public/") || path.starts_with("/v1/oauth/") || path.starts_with("/v1/session") || path == "/v1/health" {
            continue;
        }
        for headers in [&[("x-harbor-key", w.key.as_str())][..], &[("x-api-key", w.key.as_str())]] {
            let r = w.call(&method, &path, headers, Some(("application/json", "{}".into()))).await;
            assert_eq!(r.status, 401, "{method} {path}");
        }
    }
    let clubs = w.public("/v1/public/clubs").await;
    assert_eq!((clubs.status, clubs.body[0]["name"].as_str()), (200, Some("Tidewater North")));
    let plans = w.public(&format!("/v1/public/plans?club_id={}", w.club)).await;
    assert_eq!(plans.body[0]["price"], json!({ "amount_minor": 28900, "currency": "USD" }));
    let week = w.public(&format!("/v1/public/schedule?club_id={}", w.club)).await;
    assert!(week.body["classes"].as_array().unwrap().len() > 20);
    for r in [&clubs, &plans, &week] {
        assert_eq!(r.headers["cache-control"], "public, max-age=60");
        no_secrets(&r.text);
    }
    for (path, status) in [
        (format!("/v1/public/schedule?club_id={}&from=2030-01-01&to=2030-03-01", w.club), 422),
        (format!("/v1/public/schedule?club_id={}&from=2030-01-02&to=2030-01-01", w.club), 422),
        ("/v1/public/plans?club_id=0190a000-0000-7000-8000-000000000000".into(), 404),
        ("/v1/public/plans?club_id=x".into(), 400),
    ] {
        let r = w.public(&path).await;
        assert_eq!((r.status, r.body["status"].as_u64()), (status, Some(status.into())), "{path}: {}", r.text);
    }
    assert_eq!(w.call("GET", "/v1/public/clubs", &[], None).await.body["type"], "key_needed");
    assert_eq!(w.call("GET", "/v1/public/clubs", &[("x-harbor-key", "hbp_nope")], None).await.body["type"], "key_unknown");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_app_shows_only_its_clubs(pool: PgPool) {
    let mut w = World::new(pool).await;
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater South', 'America/New_York', 'USD', 'US')")
        .bind(other)
        .execute(&w.app.pool)
        .await
        .unwrap();
    let ada = w.sign_in("ada@example.com", &[]).await;
    let far = w.public(&format!("/v1/public/schedule?club_id={other}&from={}", common::day() + chrono::Days::new(2))).await.body;
    let far = far["classes"].as_array().unwrap().iter().find(|c| c["state"] == "open").unwrap()["id"].clone();
    assert_eq!(w.me(&ada, "POST", "/v1/me/bookings", Some(json!({ "class_id": far }))).await.status, 201);
    w.key = w.site(json!({ "clubs": [w.club] })).await.1;
    assert_eq!(w.public("/v1/public/clubs").await.body.as_array().unwrap().len(), 1);
    for path in ["plans", "schedule"] {
        assert_eq!(w.public(&format!("/v1/public/{path}?club_id={other}")).await.status, 404);
    }
    let cal = w.sign_in("ada@example.com", &[]).await;
    assert_eq!(w.me(&cal, "POST", "/v1/me/bookings", Some(json!({ "class_id": far }))).await.status, 404);
    // This one does not take new people, and says so before a page is shown.
    let plans = w.public(&format!("/v1/public/plans?club_id={}", w.club)).await;
    assert_eq!(plans.body[0]["can_join"], false);
    let ask = json!({ "plan_id": plans.body[0]["id"], "club_id": w.club, "return_url": BACK });
    assert_eq!(w.me(&cal, "POST", "/v1/me/memberships", Some(ask)).await.body["type"], "join_closed");
}

// --------------------------------------------------------------------- origins

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_an_apps_own_origins_are_answered(pool: PgPool) {
    let w = World::new(pool).await;
    let (_, other) = w.site(json!({ "origins": ["https://other.example.com"], "redirects": ["https://other.example.com/"] })).await;
    let first = w.call("OPTIONS", "/v1/me/bookings", &[("origin", SITE), ("access-control-request-method", "POST")], None).await;
    assert_eq!((first.status, first.headers["access-control-allow-origin"].to_str().unwrap()), (204, SITE));
    assert!(first.headers["access-control-allow-headers"].to_str().unwrap().contains("idempotency-key"));
    let good = w.public("/v1/public/clubs").await;
    assert_eq!(good.headers["access-control-allow-origin"], SITE);
    assert!(good.headers.get_all("vary").iter().any(|v| v == "origin"));
    let ada = w.sign_in("ada@example.com", &[]).await;
    let bearer = format!("Bearer {}", ada["access_token"].as_str().unwrap());
    for bad in ["https://evil.example.com", "http://www.example.com", "https://www.example.com:444", "https://www.example.com.evil.example", "null", "*"] {
        for (method, path, key) in
            [("OPTIONS", "/v1/me", ""), ("GET", "/v1/public/clubs", w.key.as_str()), ("GET", "/v1/me", ""), ("POST", "/v1/oauth/token", "")]
        {
            let r = w.call(method, path, &[("origin", bad), ("x-harbor-key", key), ("authorization", &bearer)], None).await;
            assert_eq!((r.status, r.body["type"].as_str()), (403, Some("origin_refused")), "{method} {path} from {bad}");
            assert!(r.headers.get("access-control-allow-origin").is_none(), "{bad}");
        }
    }
    // Another app's origin is known, but not with this app's key or this app's token.
    let theirs = ("origin", "https://other.example.com");
    assert_eq!(w.call("GET", "/v1/public/clubs", &[theirs, ("x-harbor-key", &w.key)], None).await.status, 403);
    assert_eq!(w.call("GET", "/v1/public/clubs", &[theirs, ("x-harbor-key", &other)], None).await.status, 200);
    assert_eq!(w.call("GET", "/v1/me", &[theirs, ("authorization", &bearer)], None).await.status, 403);
    // Staff routes and the sign-in page never answer another site, and nothing allows cookies.
    for path in ["/v1/people", "/v1/oauth/authorize", "/v1/apps"] {
        let r = w.call("GET", path, &[("origin", SITE)], None).await;
        assert!(r.headers.get("access-control-allow-origin").is_none(), "{path}");
    }
    assert!(good.headers.get("access-control-allow-credentials").is_none() && first.headers.get("access-control-allow-credentials").is_none());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn too_many_requests_are_told_when_to_come_back(pool: PgPool) {
    let w = World::new(pool).await;
    let first = w.public("/v1/public/clubs").await;
    assert_eq!(first.headers["ratelimit-policy"], "\"site\";q=120;w=60");
    assert!(first.headers["ratelimit"].to_str().unwrap().starts_with("\"site\";r=119;t="));
    sqlx::query("UPDATE members.rate SET n = 120, starts_at = to_timestamp(floor(extract(epoch FROM now()) / 60) * 60) WHERE bucket LIKE 'site:%'")
        .execute(&w.app.pool)
        .await
        .unwrap();
    let over = w.public("/v1/public/clubs").await;
    assert_eq!((over.status, over.body["type"].as_str()), (429, Some("too_many")));
    let wait: i64 = over.headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1..=60).contains(&wait));
    // A page has to be able to read the answer to act on it.
    assert_eq!(over.headers["access-control-allow-origin"], SITE);
    assert!(over.headers["access-control-expose-headers"].to_str().unwrap().contains("retry-after"));
    // Members are counted one by one, whichever app or address.
    let (ada, eve) = (w.sign_in("ada@example.com", &[]).await, w.sign_in("eve@example.com", &[]).await);
    assert_eq!(w.me(&ada, "GET", "/v1/me", None).await.headers["ratelimit-policy"], "\"member\";q=120;w=60");
    sqlx::query("UPDATE members.rate SET n = 120, starts_at = to_timestamp(floor(extract(epoch FROM now()) / 60) * 60) WHERE bucket LIKE 'member:%'")
        .execute(&w.app.pool)
        .await
        .unwrap();
    assert_eq!(w.me(&ada, "GET", "/v1/me", None).await.status, 429);
    assert_eq!(w.me(&eve, "GET", "/v1/me", None).await.status, 200);
}

// -------------------------------------------------------------------- signing in

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_signs_in_and_the_app_gets_tokens_once(pool: PgPool) {
    let w = World::new(pool).await;
    let page = w.call("GET", &w.address(&[("scope", "profile")]), &[], None).await;
    let policy = page.headers["content-security-policy"].to_str().unwrap();
    assert!(
        policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'") && policy.contains("form-action 'self' https://www.example.com")
    );
    assert!(!policy.contains("script-src") && !page.text.contains("<script"));
    assert!(page.headers["set-cookie"].to_str().unwrap().contains("HttpOnly; SameSite=Lax"));
    assert!(page.text.contains("Your name, contact details") && !page.text.contains("Your balance"));

    let (cookie, attempt, next) = w.ask_code(" ADA@example.com ", &[("scope", "bookings profile")]).await;
    assert!(next.text.contains("Check your email"));
    let code = w.code(&attempt).await.unwrap();
    // Somebody who sees the code on another device cannot use it there.
    assert_eq!(w.form("/v1/oauth/code", &[], &[("attempt", &attempt), ("code", &code)]).await.status, 400);
    let back = w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await;
    let (granted, state) = came_back(&back);
    assert_eq!(state, "st&1");
    assert_eq!(w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await.status, 400);

    let good = [("grant_type", "authorization_code"), ("code", granted.as_str()), ("redirect_uri", BACK), ("code_verifier", VERIFIER)];
    let tokens = w.token(&good).await;
    assert_eq!((tokens.status, tokens.body["scope"].as_str(), tokens.body["expires_in"].as_i64()), (200, Some("profile bookings"), Some(600)));
    assert_eq!(tokens.headers["cache-control"], "no-store");
    let me = w.me(&tokens.body, "GET", "/v1/me", None).await;
    assert_eq!((me.body["first_name"].as_str(), me.body["email"].as_str()), (Some("Ada"), Some("ada@example.com")));
    assert_eq!(w.me(&tokens.body, "GET", "/v1/me/balance", None).await.body["type"], "scope_needed");
    // The code a second time means somebody else saw it: the sign-in it made ends.
    let again = w.token(&good).await;
    assert_eq!((again.status, again.body["error"].as_str(), again.body["type"].as_str()), (400, Some("invalid_grant"), Some("invalid_grant")));
    assert_eq!(w.me(&tokens.body, "GET", "/v1/me", None).await.status, 401);
    assert_eq!(w.refresh(&tokens.body).await.status, 400);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_needs_the_right_app_address_and_verifier(pool: PgPool) {
    let w = World::new(pool).await;
    let (_, other) = w.site(json!({})).await;
    let wrong = "another-verifier-that-is-long-enough-for-rules-01";
    for (key, back, verifier) in [
        (other.as_str(), BACK, VERIFIER),
        (w.key.as_str(), "https://www.example.com/account", VERIFIER),
        (w.key.as_str(), BACK, wrong),
        (w.key.as_str(), BACK, "short"),
        (w.key.as_str(), BACK, ""),
    ] {
        let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
        let mail = w.code(&attempt).await.unwrap();
        let (code, _) = came_back(&w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &mail)]).await);
        let fields = [("client_id", key), ("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", back), ("code_verifier", verifier)];
        let r = w.form("/v1/oauth/token", &[], &fields).await;
        assert_eq!((r.status, r.body["error"].as_str()), (400, Some("invalid_grant")), "{back} {verifier}");
        sqlx::query("DELETE FROM members.rate").execute(&w.app.pool).await.unwrap();
    }
    let r = w.form("/v1/oauth/token", &[], &[("client_id", "hbp_x"), ("grant_type", "authorization_code")]).await;
    assert_eq!((r.status, r.body["error"].as_str()), (401, Some("invalid_client")));
    assert_eq!(w.token(&[("grant_type", "password")]).await.body["error"], "unsupported_grant_type");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_sent_to_an_address_that_is_not_the_apps(pool: PgPool) {
    let w = World::new(pool).await;
    for bad in [
        "https://evil.example.com/",
        "https://www.example.com/account",
        "https://www.example.com/account?from=harbor&x=1",
        "https://www.example.com/account?from=Harbor",
        "",
    ] {
        let r = w.call("GET", &w.address(&[("redirect_uri", bad)]), &[], None).await;
        assert_eq!((r.status, r.headers.get("location")), (400, None), "{bad}");
    }
    assert_eq!(w.call("GET", &w.address(&[("client_id", "hbp_x")]), &[], None).await.status, 400);
    for (field, value, error) in [
        ("response_type", "token", "unsupported_response_type"),
        ("code_challenge_method", "plain", "invalid_request"),
        ("code_challenge", "", "invalid_request"),
        ("code_challenge", "tooshort", "invalid_request"),
        ("scope", "profile staff", "invalid_scope"),
        ("state", "", "invalid_request"),
    ] {
        let r = w.call("GET", &w.address(&[(field, value)]), &[], None).await;
        let to = r.headers["location"].to_str().unwrap();
        assert!(r.status == 303 && to.starts_with(BACK) && to.contains(&format!("error={error}")), "{field}: {to}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refresh_token_works_once_and_a_second_use_ends_the_sign_in(pool: PgPool) {
    let w = World::new(pool).await;
    let first = w.sign_in("ada@example.com", &[]).await;
    let second = w.refresh(&first).await.body;
    assert_eq!(w.me(&second, "GET", "/v1/me", None).await.status, 200);
    assert_eq!(w.me(&first, "GET", "/v1/me", None).await.status, 401);
    let other = w.sign_in("ada@example.com", &[]).await;
    assert_eq!(w.refresh(&first).await.status, 400);
    for token in [&first, &second] {
        assert_eq!(w.me(token, "GET", "/v1/me", None).await.status, 401);
        assert_eq!(w.refresh(token).await.status, 400);
    }
    // Only that sign-in ends.
    assert_eq!(w.me(&other, "GET", "/v1/me", None).await.status, 200);
    let logged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'member.sign_in_reused'").fetch_one(&w.app.pool).await.unwrap_or(-1);
    assert_eq!(logged, 1);
    // At the same moment, one of two gets through at most.
    let (a, b) = tokio::join!(w.refresh(&other), w.refresh(&other));
    let mut both = [a.status, b.status];
    both.sort_unstable();
    assert_eq!(both, [200, 400]);
    // And through another app a token is nothing.
    let mine = w.sign_in("ada@example.com", &[]).await;
    let (_, key) = w.site(json!({})).await;
    let fields = [("client_id", key.as_str()), ("grant_type", "refresh_token"), ("refresh_token", mine["refresh_token"].as_str().unwrap())];
    assert_eq!(w.form("/v1/oauth/token", &[], &fields).await.status, 400);
    assert_eq!(w.refresh(&mine).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn tokens_run_out_and_signing_out_ends_them(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    sqlx::query("UPDATE members.token SET expires_at = now() WHERE kind = 'access'").execute(&w.app.pool).await.unwrap();
    assert_eq!(w.me(&ada, "GET", "/v1/me", None).await.status, 401);
    let ada = w.refresh(&ada).await.body;
    let here = w.me(&ada, "GET", "/v1/me/sessions", None).await.body;
    assert_eq!((here.as_array().unwrap().len(), here[0]["this_one"].as_bool()), (1, Some(true)));
    let out = w.form("/v1/oauth/revoke", &[("origin", SITE)], &[("client_id", &w.key), ("token", ada["refresh_token"].as_str().unwrap())]).await;
    assert_eq!(out.status, 200);
    assert_eq!((w.me(&ada, "GET", "/v1/me", None).await.status, w.refresh(&ada).await.status), (401, 400));
    assert_eq!(w.form("/v1/oauth/revoke", &[], &[("client_id", &w.key), ("token", "nobody")]).await.status, 200);

    // Signing out another device, and only one's own.
    let (one, two, eve) = (w.sign_in("ada@example.com", &[]).await, w.sign_in("ada@example.com", &[]).await, w.sign_in("eve@example.com", &[]).await);
    let theirs = w.me(&eve, "GET", "/v1/me/sessions", None).await.body[0]["id"].as_str().unwrap().to_string();
    assert_eq!(w.me(&one, "DELETE", &format!("/v1/me/sessions/{theirs}"), None).await.status, 404);
    let all = w.me(&one, "GET", "/v1/me/sessions", None).await.body;
    let second = all.as_array().unwrap().iter().find(|s| s["this_one"] == false).unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(w.me(&one, "DELETE", &format!("/v1/me/sessions/{second}"), None).await.status, 204);
    assert_eq!((w.me(&one, "GET", "/v1/me", None).await.status, w.me(&two, "GET", "/v1/me", None).await.status), (200, 401));

    // Somebody closed at the desk is out at once, and an app that is ended takes everybody with it.
    sqlx::query("UPDATE people.person SET status = 'closed' WHERE first_name = 'Ada'").execute(&w.app.pool).await.unwrap();
    assert_eq!((w.me(&one, "GET", "/v1/me", None).await.status, w.refresh(&one).await.status), (401, 400));
    let staff = with_key(&w.app, &["settings.manage"]).await;
    assert_eq!(staff.send("DELETE", &format!("/v1/apps/{}", w.id), None).await.status, 204);
    let bearer = format!("Bearer {}", eve["access_token"].as_str().unwrap());
    assert_eq!(w.call("GET", "/v1/me", &[("authorization", &bearer)], None).await.status, 401);
    assert_eq!(w.call("GET", "/v1/public/clubs", &[("x-harbor-key", &w.key)], None).await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_can_tell_whose_email_is_known(pool: PgPool) {
    let mut w = World::new(pool).await;
    w.key = w.site(json!({ "may_join": false })).await.1;
    let mut pages = Vec::new();
    for email in ["ada@example.com", "nobody@example.com", "ben@example.com"] {
        let (cookie, attempt, page) = w.ask_code(email, &[]).await;
        // A child's own email gets no code either.
        assert_eq!(w.code(&attempt).await.is_some(), email.starts_with("ada"), "{email}");
        let wrong = w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", "00000000")]).await;
        let plain = |r: &Reply| r.text.replace(email, "EMAIL").replace(&attempt, "ID");
        pages.push((page.status, plain(&page), wrong.status, plain(&wrong)));
    }
    assert!(pages.iter().all(|p| *p == pages[0]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_tabs_can_both_finish(pool: PgPool) {
    let w = World::new(pool).await;
    let (cookie, first, _) = w.ask_code("ada@example.com", &[]).await;
    let headers = [("cookie", cookie.as_str())];
    let page = w.call("GET", &w.address(&[]), &headers, None).await;
    assert_eq!(page.headers["set-cookie"].to_str().unwrap().split(';').next().unwrap(), cookie);
    let second = page.text.split("name=\"attempt\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    assert_ne!(first, second);
    for attempt in [&second, &first] {
        if w.code(attempt).await.is_none() {
            assert_eq!(w.form("/v1/oauth/email", &headers, &[("attempt", attempt), ("email", "ada@example.com")]).await.status, 200);
            w.app.run(Job::MemberCode(attempt.parse().unwrap()), None).await.unwrap();
        }
        let code = w.code(attempt).await.unwrap();
        came_back(&w.form("/v1/oauth/code", &headers, &[("attempt", attempt), ("code", &code)]).await);
    }
    // Neither a value somebody planted nor one whose attempts are all over is used again.
    let name = cookie.split('=').next().unwrap();
    for old in [format!("{name}=planted"), cookie.clone()] {
        let page = w.call("GET", &w.address(&[]), &[("cookie", &old)], None).await;
        assert_ne!(page.headers["set-cookie"].to_str().unwrap().split(';').next().unwrap(), old);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_child_without_a_birth_date_is_still_a_child(pool: PgPool) {
    let w = World::new(pool).await;
    let run = async |sql: &'static str| {
        sqlx::query(sql).execute(&w.app.pool).await.unwrap();
    };
    run("UPDATE people.person SET birth_date = NULL WHERE first_name <> 'Ada'").await;
    run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'ada@example.com' FROM people.person WHERE first_name IN ('Ben', 'Cal', 'Dee')").await;
    let offered = async || {
        sqlx::query("DELETE FROM members.rate").execute(&w.app.pool).await.unwrap();
        let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
        let code = w.code(&attempt).await.unwrap();
        let r = w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await;
        (cookie, attempt, r)
    };
    // Cal has no date either, but nothing says child. Ben has a guardian, and Dee had one.
    let (cookie, attempt, page) = offered().await;
    assert!(page.text.contains("Ada Moss") && page.text.contains("Cal Moss") && !page.text.contains("Ben") && !page.text.contains("Dee"));
    for child in ["Ben", "Dee"] {
        let id = w.person(child).await.to_string();
        assert_eq!(w.form("/v1/oauth/person", &[("cookie", &cookie)], &[("attempt", &attempt), ("person", &id)]).await.status, 200, "{child}");
    }
    // An email that only a child has leads to somebody new, never to the child.
    let (cookie, attempt, _) = w.ask_code("ben@example.com", &[]).await;
    let code = w.code(&attempt).await.unwrap();
    let page = w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await;
    assert!(page.status == 200 && page.text.contains("Your details") && !page.text.contains("Ben"));

    // The guardian acts for Ben, and Cal, who has none, is not acted for.
    let ada = w.sign_in_as("ada@example.com", w.person("Ada").await).await;
    let home = w.me(&ada, "GET", "/v1/me/household", None).await.body;
    let ben = home.as_array().unwrap().iter().find(|c| c["first_name"] == "Ben").unwrap();
    assert_eq!(ben["birth_date"], Value::Null);
    for (name, status) in [("Ben", 200), ("Cal", 404), ("Dee", 404)] {
        let id = w.person(name).await;
        assert_eq!(w.me(&ada, "GET", &format!("/v1/me/bookings?person_id={id}"), None).await.status, status, "{name}");
    }

    // The place in a household or the club's own grouping says it too, and ends a sign-in that was open.
    let cal = w.sign_in_as("ada@example.com", w.person("Cal").await).await;
    assert_eq!(w.me(&cal, "GET", "/v1/me", None).await.status, 200);
    run("UPDATE people.person SET category = 'Junior swim' WHERE first_name = 'Cal'").await;
    assert_eq!((w.me(&cal, "GET", "/v1/me", None).await.status, w.refresh(&cal).await.status), (401, 400));
    came_back(&offered().await.2);
    run("UPDATE people.person SET category = 'staff' WHERE first_name = 'Cal'").await;
    assert!(offered().await.2.text.contains("Cal Moss"));
    run("INSERT INTO people.household (id, name, primary_person_id) SELECT id, 'Moss', id FROM people.person WHERE first_name = 'Ada'").await;
    run("INSERT INTO people.household_member (id, household_id, person_id, role) SELECT c.id, h.id, c.id, 'child' FROM people.person c, people.household h WHERE c.first_name = 'Cal'").await;
    came_back(&offered().await.2);
    // A birth date settles it, whatever else is on record.
    run("UPDATE people.person SET birth_date = '1981-02-03' WHERE first_name = 'Cal'").await;
    assert!(offered().await.2.text.contains("Cal Moss"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_can_be_guessed_five_times_only(pool: PgPool) {
    let w = World::new(pool).await;
    let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
    let code = w.code(&attempt).await.unwrap();
    let wrong = format!("{:08}", (code.parse::<u32>().unwrap() + 1) % 100_000_000);
    let headers = [("cookie", cookie.as_str())];
    for _ in 0..5 {
        assert_eq!(w.form("/v1/oauth/code", &headers, &[("attempt", &attempt), ("code", &wrong)]).await.status, 200);
    }
    assert_eq!(w.form("/v1/oauth/code", &headers, &[("attempt", &attempt), ("code", &code)]).await.status, 200);
    // Codes sent are counted too: five from one place in a quarter of an hour.
    let mut last = String::new();
    for _ in 0..5 {
        last = w.form("/v1/oauth/email", &headers, &[("attempt", &attempt), ("email", "ada@example.com")]).await.text;
    }
    assert!(last.contains("Too many codes"));
    // A code that ran out is no use.
    sqlx::query("DELETE FROM members.rate").execute(&w.app.pool).await.unwrap();
    let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
    let code = w.code(&attempt).await.unwrap();
    sqlx::query("UPDATE members.attempt SET code_expires_at = now()").execute(&w.app.pool).await.unwrap();
    assert_eq!(w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn people_who_share_an_email_choose_and_new_ones_say_who_they_are(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, cal, eve) = (w.person("Ada").await, w.person("Cal").await, w.person("Eve").await);
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value) VALUES ($1, $2, 'email', 'ada@example.com')")
        .bind(Uuid::now_v7())
        .bind(cal)
        .execute(&w.app.pool)
        .await
        .unwrap();
    let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
    let headers = [("cookie", cookie.as_str())];
    // Not before the email is proven.
    let me = ada.to_string();
    assert_eq!(w.form("/v1/oauth/person", &headers, &[("attempt", &attempt), ("person", &me)]).await.status, 400);
    let code = w.code(&attempt).await.unwrap();
    let page = w.form("/v1/oauth/code", &headers, &[("attempt", &attempt), ("code", &code)]).await;
    assert!(page.text.contains("Ada Moss") && page.text.contains("Cal Moss") && !page.text.contains("Ben"));
    // Only one of those two, whatever the form says.
    let other = eve.to_string();
    assert_eq!(w.form("/v1/oauth/person", &headers, &[("attempt", &attempt), ("person", &other)]).await.status, 200);
    let cal = cal.to_string();
    let back = w.form("/v1/oauth/person", &headers, &[("attempt", &attempt), ("person", &cal)]).await;
    let tokens = w.trade(&back).await.body;
    assert_eq!(w.me(&tokens, "GET", "/v1/me", None).await.body["first_name"], "Cal");

    let (cookie, attempt, _) = w.ask_code("new@example.com", &[]).await;
    let headers = [("cookie", cookie.as_str())];
    let code = w.code(&attempt).await.unwrap();
    assert!(w.form("/v1/oauth/code", &headers, &[("attempt", &attempt), ("code", &code)]).await.text.contains("Your details"));
    let form = |born: &'static str| [("attempt", attempt.as_str()), ("first_name", "<b>Noor"), ("last_name", "Ito"), ("birth_date", born)];
    let young = w.form("/v1/oauth/person", &headers, &form("2015-01-01")).await;
    assert!(young.text.contains("You need to be 18") && young.text.contains("&lt;b&gt;Noor"));
    let (a, b) = (form("1990-01-01"), form("1990-01-01"));
    let (a, b) = tokio::join!(w.form("/v1/oauth/person", &headers, &a), w.form("/v1/oauth/person", &headers, &b));
    let back = if a.status == 303 { a } else { b };
    assert_eq!(w.trade(&back).await.status, 200);
    let made: i64 = sqlx::query_scalar("SELECT count(*) FROM people.person WHERE last_name = 'Ito'").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(made, 1);
}

// ---------------------------------------------------------- whose things they are

fn no_secrets(text: &str) {
    for s in SECRETS {
        assert!(!text.contains(s), "{s} in {text}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_answer_holds_staff_notes_or_somebody_elses_things(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let class = w.class("open").await;
    assert_eq!(w.me(&ada, "POST", "/v1/me/bookings", Some(json!({ "class_id": class }))).await.status, 201);
    let family = w.me(&ada, "GET", "/v1/me/memberships", None).await.body[0]["id"].as_str().unwrap().to_string();
    let mut read = 0;
    for path in [
        "",
        "/household",
        "/sessions",
        "/bookings",
        "/bookings?when=past",
        "/documents",
        "/balance",
        "/receipts",
        "/memberships",
        &format!("/memberships/{family}/options"),
    ] {
        let r = w.me(&ada, "GET", &format!("/v1/me{path}"), None).await;
        assert_eq!(r.status, 200, "{path}: {}", r.text);
        no_secrets(&r.text);
        read += 1;
    }
    assert_eq!(read, 10);
    let owed = w.me(&ada, "GET", "/v1/me/balance", None).await.body;
    assert_eq!((owed.as_array().unwrap().len(), owed[0]["owes_minor"].as_i64(), owed[0]["pays_with"].as_str()), (1, Some(1250), Some("Visa ending 4242")));
    let all = w.me(&ada, "GET", "/v1/me/memberships", None).await.body;
    assert_eq!((all.as_array().unwrap().len(), &all[0]["covers"]), (1, &json!(["Ada", "Cal", "Ben"])));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_adult_acts_for_their_children_and_nobody_else(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let home = w.me(&ada, "GET", "/v1/me/household", None).await.body;
    let names: Vec<_> = home.as_array().unwrap().iter().map(|c| c["first_name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Fay", "Ben"]);
    assert_eq!(home[0]["rights"], json!(["view"]));
    let class = w.class("open").await;
    // Fay may only be looked at. Cal and Gus are adults, Dee's tie has ended, and Eve and Fin are strangers.
    for (name, view, act) in
        [("Ben", 200, 201), ("Fay", 200, 404), ("Cal", 404, 404), ("Gus", 404, 404), ("Dee", 404, 404), ("Eve", 404, 404), ("Fin", 404, 404)]
    {
        let id = w.person(name).await;
        assert_eq!(w.me(&ada, "GET", &format!("/v1/me/bookings?person_id={id}"), None).await.status, view, "{name}");
        let booked = w.me(&ada, "POST", "/v1/me/bookings", Some(json!({ "class_id": class, "person_id": id }))).await;
        assert_eq!(booked.status, act, "{name}: {}", booked.text);
        assert_eq!(w.me(&ada, "POST", "/v1/me/sign-links", Some(json!({ "person_id": id }))).await.status, act, "{name}");
        let plan = w.public(&format!("/v1/public/plans?club_id={}", w.club)).await.body[0]["id"].clone();
        let quote = w.me(&ada, "POST", "/v1/me/memberships/quote", Some(json!({ "plan_id": plan, "club_id": w.club, "children": [id] }))).await;
        assert_eq!(quote.status, if act == 201 { 200 } else { 404 }, "{name}");
        // Somebody who is not there and somebody who is not yours read the same.
        if act == 404 {
            let nobody = w.me(&ada, "POST", "/v1/me/bookings", Some(json!({ "class_id": class, "person_id": Uuid::now_v7() }))).await;
            assert_eq!(booked.text, nobody.text);
        }
    }
    // On their eighteenth birthday Ben's things become Ben's own.
    let ben = w.person("Ben").await;
    sqlx::query("UPDATE people.person SET birth_date = current_date - interval '18 years' WHERE id = $1").bind(ben).execute(&w.app.pool).await.unwrap();
    assert_eq!(w.me(&ada, "GET", &format!("/v1/me/bookings?person_id={ben}"), None).await.status, 404);
    assert!(!w.me(&ada, "GET", "/v1/me/bookings", None).await.text.contains(&ben.to_string()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_members_bookings_and_memberships_are_not_there(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, eve) = (w.sign_in("ada@example.com", &[]).await, w.sign_in("eve@example.com", &[]).await);
    let class = w.class("open").await;
    let theirs = w.me(&eve, "POST", "/v1/me/bookings", Some(json!({ "class_id": class }))).await.body["id"].as_str().unwrap().to_string();
    let not_mine = w.me(&ada, "DELETE", &format!("/v1/me/bookings/{theirs}"), None).await;
    let nothing = w.me(&ada, "DELETE", &format!("/v1/me/bookings/{}", Uuid::now_v7()), None).await;
    assert_eq!((not_mine.status, &not_mine.text), (404, &nothing.text));
    let hers = w.me(&eve, "GET", "/v1/me/memberships", None).await.body[0]["id"].as_str().unwrap().to_string();
    let leave = json!({ "kind": "cancel" });
    for (method, path, body) in [("GET", "options", None), ("POST", "changes/preview", Some(leave.clone())), ("POST", "changes", Some(leave.clone()))] {
        assert_eq!(w.me(&ada, method, &format!("/v1/me/memberships/{hers}/{path}"), body).await.status, 404, "{path}");
    }
    // Covered but not paying: Cal sees the plan and the day it began, not the price, and changes nothing.
    sqlx::query("UPDATE people.person_contact SET person_id = $1 WHERE lower(value) = 'gus@example.com'")
        .bind(w.person("Cal").await)
        .execute(&w.app.pool)
        .await
        .unwrap();
    let cal = w.sign_in("gus@example.com", &[]).await;
    let seen = w.me(&cal, "GET", "/v1/me/memberships", None).await;
    let family = seen.body.as_array().unwrap().iter().find(|m| m["plan"] == "Family").unwrap().clone();
    assert_eq!((family["pays"].as_bool(), &family["price"], &family["covers"]), (Some(false), &Value::Null, &json!(["Cal"])));
    assert!(!seen.text.contains("28900") && !seen.text.contains("12900"));
    let id = family["id"].as_str().unwrap();
    assert_eq!(w.me(&cal, "POST", &format!("/v1/me/memberships/{id}/changes"), Some(leave)).await.status, 404);
    assert_eq!(w.me(&cal, "GET", "/v1/me/balance", None).await.body, json!([]));
    assert_eq!(w.me(&cal, "GET", "/v1/me/receipts", None).await.body["receipts"], json!([]));
}

// --------------------------------------------------------------- doing things

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_changes_only_their_contact_details(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let bearer = format!("Bearer {}", ada["access_token"].as_str().unwrap());
    let send = async |version: &str, body: Value| {
        let headers = [("authorization", bearer.as_str()), ("if-match", version)];
        w.call("PATCH", "/v1/me", &headers, Some(("application/json", body.to_string()))).await
    };
    let before = w.me(&ada, "GET", "/v1/me", None).await;
    let version = before.headers["etag"].to_str().unwrap().to_string();
    assert_eq!(w.me(&ada, "PATCH", "/v1/me", Some(json!({ "phone": "" }))).await.status, 428);
    let body = json!({ "preferred_name": "Addie", "phone": "(212) 555-0199", "address": { "line1": "2 Quay Road", "city": "Tidewater", "country": "us" }, "last_name": "Queen", "status": "closed", "email": "x@example.com" });
    let after = send(&version, body).await;
    assert_eq!(after.status, 200, "{}", after.text);
    assert_eq!(
        (after.body["preferred_name"].as_str(), after.body["last_name"].as_str(), after.body["email"].as_str()),
        (Some("Addie"), Some("Moss"), Some("ada@example.com"))
    );
    assert_eq!((after.body["address"]["country"].as_str(), after.body["phone"].as_str().unwrap().ends_with("0199")), (Some("US"), true));
    assert_eq!(send(&version, json!({ "phone": "" })).await.status, 412);
    let now = after.headers["etag"].to_str().unwrap().to_string();
    assert_eq!(send(&now, json!({ "phone": "abc" })).await.body["field"], "phone");
    assert_eq!(send(&now, json!({ "phone": "" })).await.body["phone"], Value::Null);
    let who: Value = sqlx::query_scalar("SELECT actor FROM platform.audit_log WHERE action = 'person.updated' ORDER BY id DESC LIMIT 1")
        .fetch_one(&w.app.pool)
        .await
        .unwrap();
    assert_eq!((who["kind"].as_str(), who["name"].as_str()), (Some("member"), Some("Ada Moss")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn booking_twice_is_done_once_and_lists_come_in_pages(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, eve) = (w.sign_in("ada@example.com", &[]).await, w.sign_in("eve@example.com", &[]).await);
    let class = w.class("open").await;
    let body = json!({ "class_id": class }).to_string();
    let book = async |who: &Value| {
        let bearer = format!("Bearer {}", who["access_token"].as_str().unwrap());
        w.call("POST", "/v1/me/bookings", &[("authorization", &bearer), ("idempotency-key", "k1")], Some(("application/json", body.clone()))).await
    };
    let (a, b) = tokio::join!(book(&ada), book(&ada));
    assert_eq!((a.status, b.status, &a.text), (201, 201, &b.text));
    // The same key from somebody else is another request.
    assert_ne!(book(&eve).await.body["id"], a.body["id"]);
    assert_eq!(w.me(&ada, "POST", "/v1/me/bookings", Some(json!({ "class_id": class }))).await.status, 409);
    let full = w.class("waitlist").await;
    assert_eq!(w.me(&ada, "POST", "/v1/me/bookings", Some(json!({ "class_id": full }))).await.status, 409);
    let waiting = w.me(&ada, "POST", "/v1/me/bookings", Some(json!({ "class_id": full, "or_wait": true }))).await.body;
    assert_eq!((waiting["state"].as_str(), waiting["in_line"].as_i64()), (Some("waiting"), Some(1)));
    let one = w.me(&ada, "GET", "/v1/me/bookings?limit=1", None).await.body;
    let two = w.me(&ada, "GET", &format!("/v1/me/bookings?limit=1&after={}", one["next"].as_str().unwrap()), None).await.body;
    assert_eq!((one["bookings"].as_array().unwrap().len(), two["bookings"].as_array().unwrap().len(), &two["next"]), (1, 1, &Value::Null));
    assert_ne!(one["bookings"][0]["id"], two["bookings"][0]["id"]);
    let gone = w.me(&ada, "DELETE", &format!("/v1/me/bookings/{}", a.body["id"].as_str().unwrap()), None).await;
    assert_eq!((gone.status, gone.body["state"].as_str()), (200, Some("cancelled")));
    let page = w.me(&ada, "GET", "/v1/me/receipts?limit=2", None).await.body;
    assert_eq!((page["receipts"].as_array().unwrap().len(), page["next"].is_string()), (2, true));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn joining_freezing_and_leaving_follow_the_plan(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let plans = w.public(&format!("/v1/public/plans?club_id={}", w.club)).await.body;
    let mut ask = json!({ "plan_id": plans[0]["id"], "club_id": w.club, "children": [w.person("Ben").await], "return_url": "https://evil.example.com/" });
    // Nobody is sent to pay and then on to somewhere the app does not own.
    for bad in ["https://evil.example.com/", "https://www.example.com@evil.example.com/", "//www.example.com", "javascript:alert(1)", "http://www.example.com/"]
    {
        ask["return_url"] = bad.into();
        assert_eq!(w.me(&ada, "POST", "/v1/me/memberships", Some(ask.clone())).await.body["field"], "return_url", "{bad}");
        let page = json!({ "club_id": w.club, "purpose": "pay", "return_url": bad });
        assert_eq!(w.me(&ada, "POST", "/v1/me/payment-pages", Some(page)).await.body["field"], "return_url", "{bad}");
    }
    ask["return_url"] = format!("{SITE}/welcome").into();
    let joined = w.me(&ada, "POST", "/v1/me/memberships", Some(ask)).await;
    assert_eq!((joined.status, joined.body["pay_url"].as_str()), (201, Some("https://www.example.com/welcome?payment=done")), "{}", joined.text);
    let id = joined.body["membership_id"].as_str().unwrap();
    let at = |n: u64| common::day() + chrono::Days::new(n);
    let short = json!({ "kind": "freeze", "from": at(3), "until": at(5) });
    assert_eq!(w.me(&ada, "POST", &format!("/v1/me/memberships/{id}/changes/preview"), Some(short)).await.status, 422);
    let freeze = json!({ "kind": "freeze", "from": at(3), "until": at(30) });
    assert_eq!(w.me(&ada, "POST", &format!("/v1/me/memberships/{id}/changes/preview"), Some(freeze.clone())).await.status, 200);
    assert_eq!(w.me(&ada, "POST", &format!("/v1/me/memberships/{id}/changes"), Some(freeze)).await.status, 201);
    let options = w.me(&ada, "GET", &format!("/v1/me/memberships/{id}/options"), None).await.body;
    assert!(options["freeze"].is_null() && options["note"].is_string());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_not_joined_yet_says_so(pool: PgPool) {
    let mut w = World::new(pool).await;
    w.parts = Arc::new(NotYet);
    let ada = w.sign_in("ada@example.com", &[]).await;
    let r = w.public(&format!("/v1/public/schedule?club_id={}", w.club)).await;
    assert_eq!((r.status, r.body["type"].as_str()), (501, Some("not_ready")));
    assert_eq!(w.me(&ada, "GET", "/v1/me/receipts", None).await.status, 501);
    // These need nobody else.
    for path in ["", "/household", "/memberships", "/balance"] {
        assert_eq!(w.me(&ada, "GET", &format!("/v1/me{path}"), None).await.status, 200, "{path}");
    }
}

// ---------------------------------------------------------- apps and the reference

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_look_after_apps(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    assert_eq!(with_key(&w.app, &["people.read", "people.write"]).await.get("/v1/apps").await.status, 403);
    let staff = with_key(&w.app, &["settings.manage"]).await;
    let all = staff.get("/v1/apps").await.body;
    assert_eq!((all[0]["signed_in"].as_i64(), all[0]["version"].as_i64()), (Some(1), Some(1)));
    let path = format!("/v1/apps/{}", w.id);
    let less = json!({ "name": "Website", "origins": [SITE], "redirects": [BACK], "scopes": ["profile"] });
    assert_eq!(staff.send("PUT", &path, Some(less.clone())).await.status, 428);
    let staff = staff.with("if-match", "\"1\"");
    assert_eq!(staff.send("PUT", &path, Some(less.clone())).await.status, 200);
    assert_eq!(staff.send("PUT", &path, Some(less)).await.status, 412);
    // What is taken from the app is taken from members signed in now, and stays gone after a refresh.
    assert_eq!(w.me(&ada, "GET", "/v1/me/balance", None).await.status, 403);
    assert_eq!(w.refresh(&ada).await.body["scope"], "profile");
    for bad in [
        json!({ "name": "" }),
        json!({ "name": "x", "origins": ["*"] }),
        json!({ "name": "x", "scopes": ["staff"] }),
        json!({ "name": "x", "may_join": true }),
        json!({ "name": "x", "clubs": [] }),
    ] {
        assert_eq!(staff.send("POST", "/v1/apps", Some(bad.clone())).await.status, 422, "{bad}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_description_is_complete_and_the_reference_has_every_route(pool: PgPool) {
    let w = World::new(pool).await;
    let spec = w.call("GET", "/v1/openapi.json", &[("origin", "https://anywhere.example")], None).await;
    assert_eq!(spec.headers["access-control-allow-origin"], "*");
    let page = w.call("GET", "/v1/reference", &[], None).await;
    assert!(page.status == 200 && !page.text.contains("<script") && !page.text.contains("src=\"http"));
    for (path, item) in spec.body["paths"].as_object().unwrap() {
        for (method, o) in item.as_object().unwrap() {
            let at = format!("{method} {path}");
            let id = o["operationId"].as_str().unwrap_or_else(|| panic!("{at} has no operationId"));
            assert!(o["summary"].as_str().is_some_and(|s| !s.is_empty()), "{at} has no summary");
            assert!(o["security"].is_array(), "{at} does not say who may call it");
            assert!(page.text.contains(&format!("id=\"{id}\"")), "{at} is not in the reference");
            for (code, r) in o["responses"].as_object().unwrap() {
                assert!(r["description"].as_str().is_some_and(|d| !d.is_empty()), "{at} {code} has no description");
            }
        }
    }
    for file in ["page.css", "figtree.woff2"] {
        assert_eq!(w.call("GET", &format!("/v1/pages/{file}"), &[], None).await.status, 200, "{file}");
    }
}
