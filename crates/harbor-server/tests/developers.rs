//! What another website, and a member signed in on it, can and cannot do. The people are:
//! Ada and Cal, partners. Ben and Fay, Ada's young children, Fay only to look at. Gus, Ada's
//! grown son. Dee, whose tie to Ada has ended. Eve, who has nothing to do with any of them, and Fin, a child of Eve.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use common::{Browser, Described, actor, app, described, folder, with_key};
use harbor::address::{Address, COUNTED_AS, EDGE_RAN, EDGE_SAW};
use harbor::app::{App, Job, behind, router, router_with};
use harbor::developer::open;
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
                "id,plan_id,club_id,payer_person_id,state,starts_on,ends_on,commitment_ends_on,billed_through,amount,currency\nM1,L1,C1,P1,active,2024-01-01,,,2030-05-31,289.00,USD\nM2,L2,C1,P5,active,2024-01-01,,,2030-05-31,777.00,USD\nM3,L2,C1,P5,active,2024-01-01,,,2030-05-31,129.00,USD\n",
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
        // The import leaves the billing with the system before. Here Harbor has taken it over.
        let taken =
            "SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here', charge_from = now() - interval '1 day' WHERE area = 'payments'";
        sqlx::raw_sql(taken).execute(&app.pool).await.unwrap();
        let mut world = World { app, parts: Arc::new(Sample::default()), club, key: String::new(), id: Uuid::nil() };
        (world.id, world.key) = world.site(json!({ "may_join": true })).await;
        world
    }

    /// The first to sign in, who may do everything.
    async fn admin(&self) -> Browser {
        Browser::staff(&self.app, "ivy@example.com", &[]).await
    }

    /// Registers an app, with these fields in place of the usual ones.
    async fn site(&self, with: Value) -> (Uuid, String) {
        let mut body = json!({ "name": "Tidewater website", "origins": [SITE], "redirects": [BACK], "scopes": ["profile", "bookings", "membership", "documents", "billing", "entry"] });
        body.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        let made = self.admin().await.post("/v1/apps", body).await;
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
        let reply = behind(self.app.clone(), self.parts.clone()).oneshot(r.unwrap()).await.unwrap();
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
        // What each request of the client carries.
        let key = Uuid::now_v7().to_string();
        self.call(method, path, &[("authorization", &bearer), ("origin", SITE), ("idempotency-key", &key)], body.map(|b| ("application/json", b.to_string())))
            .await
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

/// Every route that is not open to anyone.
fn closed_routes() -> Vec<(String, String)> {
    described().into_iter().filter(|r| !r.open).map(|r| (r.method, r.path)).collect()
}

/// All that a key can be allowed.
fn for_a_key() -> Vec<String> {
    auth::PERMISSIONS.iter().filter(|p| !auth::NEVER_FOR_A_KEY.contains(p)).map(|p| p.to_string()).collect()
}

// ------------------------------------------------------------- who reaches what

/// The whole program as a club runs it, with things there to find: a member who is signed in, a website and staff.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_and_websites_have_no_address_in_an_install(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let bearer = format!("Bearer {}", ada["access_token"].as_str().unwrap());
    let key = auth::create_key(&w.app.pool, "all", &for_a_key()).await.unwrap();
    let staff = format!("harbor={}", w.admin().await.token());
    let rows = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT (SELECT count(*) FROM members.attempt) + (SELECT count(*) FROM members.session) + (SELECT count(*) FROM members.app)",
        )
        .fetch_one(&w.app.pool)
        .await
        .unwrap()
    };
    let before = rows().await;
    for (method, path) in common::closed(w.club) {
        for (name, value) in [("authorization", bearer.as_str()), ("x-harbor-key", &w.key), ("x-api-key", &key), ("cookie", &staff), ("accept", "*/*")] {
            for server in [router(w.app.clone()), router_with(w.app.clone(), w.parts.clone())] {
                let ask = async |path: &str| {
                    let r = Request::builder().method(method.as_str()).uri(path).header("origin", SITE).header("x-harbor-request", "1");
                    let r = r.header(name, value).header("content-type", "application/json").body(Body::from(r#"{"email":"ada@example.com"}"#)).unwrap();
                    let (head, body) = server.clone().oneshot(r).await.unwrap().into_parts();
                    (head.status, head.headers, axum::body::to_bytes(body, 100_000).await.unwrap())
                };
                let reply = ask(&path).await;
                assert_eq!(reply.0, 404, "{method} {path} with {name}");
                // Not a header more or less than an address that nobody ever thought of.
                assert_eq!(reply, ask("/v1/nothing-here").await, "{method} {path} with {name}");
            }
        }
    }
    assert_eq!(rows().await, before);
    // What it says about itself names none of them either.
    let said = w.call("GET", "/v1/openapi.json", &[], None).await;
    let paths = said.body["paths"].as_object().unwrap();
    assert!(paths.contains_key("/v1/people") && !paths.keys().any(|p| open::is_closed(p)));
    let all = &said.body["components"];
    let (text, page) = (said.text.as_str(), w.call("GET", "/v1/reference", &[], None).await.text);
    assert!(said.body["tags"].is_null() && all["securitySchemes"]["staff"].is_object() && all["schemas"]["Problem"].is_object());
    for way in ["member", "publishable_key"] {
        assert!(all["securitySchemes"][way].is_null(), "{way}");
    }
    for name in all["schemas"].as_object().unwrap().keys() {
        assert!(text.contains(&format!("\"#/components/schemas/{name}\"")), "nothing uses {name}");
    }
    assert!(all["schemas"]["PublicPlan"].is_null() && all["schemas"]["Tokens"].is_null());
    for heading in ["Public", "Member sign-in", "Me", "Developers"] {
        assert!(!page.contains(&format!("<h2>{heading}</h2>")), "{heading}");
    }
    // The way past the door is for these tests. No program that is started takes it.
    for program in [include_str!("../src/main.rs"), include_str!("../src/aws.rs")] {
        assert!(!program.contains("behind"));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_token_reaches_no_staff_route(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let token = ada["access_token"].as_str().unwrap();
    let (bearer, mut tried, mut moving) = (format!("Bearer {token}"), 0, 0);
    let session = format!("harbor={token}; __Host-harbor={token}");
    for (method, path) in closed_routes() {
        if path == "/v1/me" || path.starts_with("/v1/me/") {
            continue;
        }
        for headers in [&[("authorization", bearer.as_str())][..], &[("x-api-key", token)], &[("cookie", &session), ("x-harbor-request", "1")]] {
            let r = w.call(&method, &path, headers, Some(("application/json", "{}".into()))).await;
            assert_eq!(r.status, 401, "{method} {path} with {headers:?}: {}", r.text);
            tried += 1;
            moving += i32::from(path.starts_with("/v1/moves") || path.starts_with("/v1/feeds"));
        }
    }
    assert!(tried > 60, "{tried}");
    assert!(moving > 150, "moving a club is for staff only, each route tried in three ways: {moving}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_but_a_members_own_token_opens_their_things(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = auth::create_key(&w.app.pool, "all", &for_a_key()).await.unwrap();
    let ada = w.sign_in("ada@example.com", &[]).await;
    let (key, refresh) = (format!("Bearer {}", w.key), format!("Bearer {}", ada["refresh_token"].as_str().unwrap()));
    let staff_bearer = format!("Bearer {staff}");
    let mut tried = 0;
    for (method, path) in closed_routes().into_iter().filter(|r| r.1 == "/v1/me" || r.1.starts_with("/v1/me/")) {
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
    for (method, path) in closed_routes() {
        if path.starts_with("/v1/public/") {
            continue;
        }
        for headers in [&[("x-harbor-key", w.key.as_str())][..], &[("x-api-key", w.key.as_str())]] {
            let r = w.call(&method, &path, headers, Some(("application/json", "{}".into()))).await;
            assert_eq!(r.status, 401, "{method} {path}");
        }
    }
    // What is open to anyone answers the key as it answers somebody without one.
    let mut open_to_all = 0;
    for Described { method, path, .. } in described().into_iter().filter(|r| r.open && !r.path.starts_with("/v1/oauth/")) {
        let body = || Some(("application/json", "{}".into()));
        let anyone = w.call(&method, &path, &[], body()).await;
        for name in ["x-harbor-key", "x-api-key"] {
            let r = w.call(&method, &path, &[(name, w.key.as_str())], body()).await;
            assert_eq!((r.status, &r.text), (anyone.status, &anyone.text), "{method} {path} with {name}");
            open_to_all += 1;
        }
    }
    assert!(open_to_all > 10, "{open_to_all}");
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
    assert_eq!(w.call("GET", "/v1/public/clubs", &[], None).await.body["type"], "site_key_needed");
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_made_up_address_is_no_way_around_a_limit(pool: PgPool) {
    let w = World::new(pool).await;
    let key = Uuid::now_v7().to_string();
    // What the function at the edge wrote, and what the caller sends beside it.
    let ask = async |saw: &str, ran: Option<&str>, forwarded: &str| {
        let mut r = Request::get("/v1/public/clubs").header("x-harbor-key", &w.key).header("x-forwarded-for", forwarded).header(EDGE_SAW, saw);
        if let Some(ran) = ran {
            r = r.header(EDGE_RAN, ran);
        }
        let mut r = r.body(Body::empty()).unwrap();
        let from = Address::from_the_edge(r.headers(), &key);
        r.extensions_mut().insert(from);
        behind(w.app.clone(), w.parts.clone()).oneshot(r).await.unwrap().status().as_u16()
    };
    let full = async || {
        sqlx::query("UPDATE members.rate SET n = 120, starts_at = to_timestamp(floor(extract(epoch FROM now()) / 60) * 60) WHERE bucket LIKE 'site:%'")
            .execute(&w.app.pool)
            .await
            .unwrap();
    };
    assert_eq!(ask("203.0.113.9", Some(&key), "203.0.113.9").await, 200);
    full().await;
    for made_up in ["10.0.0.1", "203.0.113.10, 10.0.0.2", "203.0.113.10, 203.0.113.9, 198.51.100.7"] {
        assert_eq!(ask("203.0.113.9", Some(&key), made_up).await, 429, "{made_up}");
    }
    assert_eq!(ask("203.0.113.10", Some(&key), "203.0.113.9").await, 200);
    // Where the function has not run, the caller wrote all of it. Everybody then counts as one.
    assert_eq!(ask("192.0.2.1", None, "192.0.2.1").await, 200);
    full().await;
    for (saw, ran) in [("192.0.2.2", None), ("192.0.2.3", Some("a guess")), ("192.0.2.4", Some(""))] {
        assert_eq!(ask(saw, ran, saw).await, 429, "{saw}");
    }
}

#[test]
fn an_address_counts_only_when_the_edge_wrote_it() {
    let read = |sent: &[(&'static str, &str)], key: &str| {
        let mut headers = HeaderMap::new();
        for (name, value) in sent {
            headers.append(HeaderName::from_static(name), HeaderValue::from_str(value).unwrap());
        }
        Address::from_the_edge(&headers, key).0
    };
    let ran = (EDGE_RAN, "the key");
    // An address has one form, however it is written.
    for (saw, counted) in [
        ("203.0.113.9", "203.0.113.9"),
        ("2001:DB8:0:0::9", "2001:db8::9"),
        ("2001:0db8:0000:0000:0000:0000:0000:0009", "2001:db8::9"),
        ("::ffff:203.0.113.9", "203.0.113.9"),
    ] {
        assert_eq!(read(&[(EDGE_SAW, saw), ran], "the key"), counted);
    }
    let saw = (EDGE_SAW, "203.0.113.9");
    for (sent, key) in [
        (&[][..], "the key"),
        (&[ran], "the key"),
        (&[saw], "the key"),
        (&[("x-forwarded-for", "203.0.113.9"), ran], "the key"),
        (&[saw, (EDGE_RAN, "another key")], "the key"),
        (&[saw, (EDGE_RAN, "")], ""),
        // Two of a name, apart or joined by the gateway, are never what the function wrote.
        (&[saw, (EDGE_SAW, "192.0.2.1"), ran], "the key"),
        (&[saw, (EDGE_RAN, "a guess"), ran], "the key"),
        (&[(EDGE_SAW, "203.0.113.9,192.0.2.1"), ran], "the key"),
        (&[(EDGE_SAW, "nobody"), ran], "the key"),
        (&[(EDGE_SAW, ""), ran], "the key"),
    ] {
        assert_eq!(read(sent, key), "unknown", "{sent:?}");
    }
    assert_eq!(Address("unknown".into()).known(), None);
    assert_eq!(Address("203.0.113.9".into()).known(), Some("203.0.113.9"));
}

#[test]
fn a_caller_learns_only_whether_a_named_address_is_theirs() {
    let ask = |named: &str| {
        Address("203.0.113.9".into()).is_it(&HeaderMap::from_iter([(HeaderName::from_static(COUNTED_AS), HeaderValue::from_str(named).unwrap())]))
    };
    assert_eq!(ask("203.0.113.9").unwrap(), "yes");
    assert_eq!(ask("::ffff:203.0.113.9").unwrap(), "yes");
    assert_eq!(ask("192.0.2.1").unwrap(), "no");
    assert_eq!(ask("").unwrap(), "no");
    assert!(Address("203.0.113.9".into()).is_it(&HeaderMap::new()).is_none());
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
    let second = w.refresh(&second).await.body;
    // The one before the last was followed by a token that was used, so somebody else has it.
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
    // At the same moment, for whoever did not hear the first answer, and only one of the two works after.
    let (a, b) = tokio::join!(w.refresh(&other), w.refresh(&other));
    assert_eq!((a.status, b.status), (200, 200));
    let (a, b) = (w.me(&a.body, "GET", "/v1/me", None).await.status, w.me(&b.body, "GET", "/v1/me", None).await.status);
    assert!([(200, 401), (401, 200)].contains(&(a, b)), "{a} {b}");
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
    assert_eq!(w.admin().await.send("DELETE", &format!("/v1/apps/{}", w.id), None, None).await.status, 204);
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
    // Staff who know better say so, and a birth date settles it, whatever else is on record.
    run("UPDATE people.person SET adult_said = true WHERE first_name = 'Cal'").await;
    assert!(offered().await.2.text.contains("Cal Moss"));
    run("UPDATE people.person SET birth_date = '2016-02-03' WHERE first_name = 'Cal'").await;
    came_back(&offered().await.2);
    run("UPDATE people.person SET birth_date = '1981-02-03', adult_said = false WHERE first_name = 'Cal'").await;
    assert!(offered().await.2.text.contains("Cal Moss"));
}

/// At any hour one of the two clubs is on another day than UTC.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_a_block_and_a_freeze_go_by_the_day_at_the_club(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, eve) = (w.person("Ada").await, w.person("Eve").await);
    let token = w.sign_in("ada@example.com", &[]).await;
    let run = async |sql: &str| {
        sqlx::query(sqlx::AssertSqlSafe(
            sql.replace("DAY", "platform.today((SELECT id FROM platform.club))").replace("ADA", &ada.to_string()).replace("EVE", &eve.to_string()),
        ))
        .execute(&w.app.pool)
        .await
        .unwrap();
    };
    let kept_out = async || sqlx::query_scalar::<_, bool>("SELECT people.kept_out($1)").bind(eve).fetch_one(&w.app.pool).await.unwrap();
    let list = async || w.me(&token, "GET", "/v1/me/memberships", None).await.body;
    run("INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), 'EVE', '{sign_in}', 'x', '2020-01-01', '{}')")
        .await;
    run("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) SELECT gen_random_uuid(), id, '2020-01-01', '2020-01-02' FROM memberships.membership m WHERE state = 'active' AND EXISTS (SELECT 1 FROM billing.account a WHERE a.id = m.account_id AND a.person_id = 'ADA')").await;
    for zone in ["Pacific/Pago_Pago", "Pacific/Kiritimati"] {
        run(&format!("UPDATE platform.club SET time_zone = '{zone}'")).await;
        for (last, holds) in [("DAY", true), ("DAY - 1", false)] {
            run(&format!("UPDATE people.block SET ends_on = {last}")).await;
            assert_eq!(kept_out().await, holds, "{zone}: {last}");
            run(&format!("UPDATE memberships.membership_freeze SET ends_on = {last}")).await;
            assert_eq!(list().await[0]["freeze"].is_object(), holds, "{zone}: {last}");
        }
        for (first, holds) in [("DAY", true), ("DAY + 1", false)] {
            run(&format!("UPDATE people.block SET starts_on = {first}, ends_on = NULL")).await;
            assert_eq!(kept_out().await, holds, "{zone}: {first}");
            run("UPDATE people.block SET starts_on = '2020-01-01'").await;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_say_who_is_an_adult_when_there_is_no_birth_date(pool: PgPool) {
    let w = World::new(pool).await;
    let (reads, writes) = (with_key(&w.app, &["people.read"]).await, common::with_person(&w.app, &["people.write"]).await);
    let gus = w.person("Gus").await;
    let path = format!("/v1/people/{gus}/adult");
    let say = async |adult: Value, how: &str| writes.send("PUT", &path, Some(json!({ "adult": adult, "how": how }))).await;
    assert_eq!(say(json!(true), "Saw an identity card").await.status, 409);
    // Gus has a guardian on record, so without the date it says child.
    sqlx::query("UPDATE people.person SET birth_date = NULL WHERE id = $1").bind(gus).execute(&w.app.pool).await.unwrap();
    let seen = async || {
        let p = reads.get(&format!("/v1/people/{gus}")).await.body;
        let child = reads.get("/v1/people?standing=no_guardian").await.body.to_string().contains(&gus.to_string());
        (p["adult"].as_bool().unwrap(), p["adult_said"].as_bool(), child)
    };
    sqlx::query("UPDATE people.relationship SET rights = '{view}' WHERE to_person_id = $1").bind(gus).execute(&w.app.pool).await.unwrap();
    assert_eq!(seen().await, (false, None, true));
    for how in [" ".to_string(), "x".repeat(201)] {
        assert_eq!(say(json!(true), &how).await.body["field"], "how");
    }
    assert_eq!(reads.send("PUT", &path, Some(json!({ "adult": true, "how": "x" }))).await.status, 403);
    assert_eq!(writes.send("PUT", &format!("/v1/people/{}/adult", Uuid::now_v7()), Some(json!({ "adult": true, "how": "x" }))).await.status, 404);
    // How they know is somebody's word.
    let key = with_key(&w.app, &["people.write"]).await;
    assert_eq!(key.send("PUT", &path, Some(json!({ "adult": true, "how": "x" }))).await.status, 403);

    let said = say(json!(true), "Saw an identity card").await;
    assert_eq!((said.status.as_u16(), said.body), (200, json!({ "person_id": gus, "birth_date": null, "adult_said": true })));
    assert_eq!(seen().await, (true, Some(true), false));
    let token = w.sign_in("gus@example.com", &[]).await;
    assert_eq!(w.me(&token, "GET", "/v1/me", None).await.status, 200);
    // Said to be a child: the sign-in ends, and stays ended when the word is taken back.
    assert_eq!(say(json!(false), "A parent called").await.status, 200);
    assert_eq!((seen().await, w.me(&token, "GET", "/v1/me", None).await.status), ((false, Some(false), true), 401));
    assert_eq!(say(json!(true), "Saw an identity card").await.status, 200);
    assert_eq!((w.me(&token, "GET", "/v1/me", None).await.status, w.refresh(&token).await.status), (401, 400));
    assert_eq!(say(Value::Null, "Said by mistake").await.status, 200);
    assert_eq!(seen().await, (false, None, true));
    let log: Vec<(Value, Value, Value)> =
        sqlx::query_as("SELECT actor->'name', before, after FROM platform.audit_log WHERE action = 'person.adult_said' AND person_id = $1 ORDER BY id")
            .bind(gus)
            .fetch_all(&w.app.pool)
            .await
            .unwrap();
    assert_eq!((log.len(), log[0].0.as_str().unwrap().starts_with("person-")), (4, true), "by the name of whoever said it");
    assert_eq!((&log[1].1, &log[1].2), (&json!({ "adult_said": true }), &json!({ "adult_said": false, "reason": "A parent called" })));
    let told = with_key(&w.app, &["people.read", "memberships.read"]).await.get(&format!("/v1/people/{gus}/timeline")).await.body;
    let told: Vec<_> = told["past"].as_array().unwrap().iter().filter(|e| e["kind"] == "person").map(|e| (e["title"].clone(), e["text"].clone())).collect();
    assert_eq!(told[0], (json!("Took back whether they are an adult"), json!("Said by mistake")));
    assert_eq!(told[2], (json!("Said they are a child"), json!("A parent called")));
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

/// Waits until a request is held up by a lock of another session.
async fn held_up(pool: &PgPool) {
    for _ in 0..500 {
        let waits: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock')")
            .fetch_one(pool)
            .await
            .unwrap();
        if waits {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("nothing waits");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_proves_only_the_email_it_was_sent_to(pool: PgPool) {
    let w = World::new(pool).await;
    // Every statement that proves an attempt stops before it touches the row, for as long as the test holds the lock.
    for sql in [
        "CREATE FUNCTION stop() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF current_query() NOT LIKE '%SET email%' THEN PERFORM pg_advisory_xact_lock(41); END IF; RETURN NULL; END $$",
        "CREATE TRIGGER stop BEFORE UPDATE OF proven_at ON members.attempt FOR EACH STATEMENT EXECUTE FUNCTION stop()",
    ] {
        sqlx::query(sql).execute(&w.app.pool).await.unwrap();
    }
    let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
    let (headers, code) = ([("cookie", cookie.as_str())], w.code(&attempt).await.unwrap());
    let mut holder = w.app.pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock(41)").execute(&mut *holder).await.unwrap();
    let fields = [("attempt", attempt.as_str()), ("code", code.as_str())];
    let between = async {
        held_up(&w.app.pool).await;
        let other = w.form("/v1/oauth/email", &headers, &[("attempt", &attempt), ("email", "eve@example.com")]).await;
        w.app.run(Job::MemberCode(attempt.parse().unwrap()), None).await.unwrap();
        sqlx::query("SELECT pg_advisory_unlock(41)").execute(&mut *holder).await.unwrap();
        other.status
    };
    let (answer, other) = tokio::join!(w.form("/v1/oauth/code", &headers, &fields), between);
    assert_eq!((answer.status, other), (200, 200), "{}", answer.text);
    assert!(answer.text.contains("That code is not right"));
    let proven: bool = sqlx::query_scalar("SELECT proven_at IS NOT NULL FROM members.attempt").fetch_one(&w.app.pool).await.unwrap();
    assert!(!proven);
    let eve = w.person("Eve").await.to_string();
    assert_eq!(w.form("/v1/oauth/person", &headers, &[("attempt", &attempt), ("person", &eve)]).await.status, 400);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM members.session").fetch_one(&w.app.pool).await.unwrap(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_proven_attempt_keeps_its_email(pool: PgPool) {
    let w = World::new(pool).await;
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'ada@example.com' FROM people.person WHERE first_name = 'Cal'")
        .execute(&w.app.pool)
        .await
        .unwrap();
    let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
    let (headers, code) = ([("cookie", cookie.as_str())], w.code(&attempt).await.unwrap());
    assert!(w.form("/v1/oauth/code", &headers, &[("attempt", &attempt), ("code", &code)]).await.text.contains("Who is signing in?"));
    assert_eq!(w.form("/v1/oauth/email", &headers, &[("attempt", &attempt), ("email", "eve@example.com")]).await.status, 400);
    // A job that comes late sends nothing more.
    w.app.run(Job::MemberCode(attempt.parse().unwrap()), None).await.unwrap();
    let now: (String, bool, bool) =
        sqlx::query_as("SELECT email, proven_at IS NOT NULL, code_hash IS NULL FROM members.attempt").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(now, ("ada@example.com".into(), true, true));
    // Ten minutes later the proof is no use, and the last step asks for it too.
    let ada = w.person("Ada").await.to_string();
    sqlx::query("UPDATE members.attempt SET proven_at = now() - interval '11 minutes'").execute(&w.app.pool).await.unwrap();
    assert_eq!(w.form("/v1/oauth/person", &headers, &[("attempt", &attempt), ("person", &ada)]).await.status, 400);
    sqlx::query("UPDATE members.attempt SET proven_at = now()").execute(&w.app.pool).await.unwrap();
    came_back(&w.form("/v1/oauth/person", &headers, &[("attempt", &attempt), ("person", &ada)]).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_gets_in_with_what_ends_at_the_same_moment(pool: PgPool) {
    let w = World::new(pool).await;
    for sql in [
        "UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE lower(value) = 'ada@example.com'",
        "UPDATE people.person SET status = 'closed' WHERE first_name = 'Ada'",
        "UPDATE people.person SET birth_date = '2016-02-03' WHERE first_name = 'Ada'",
        "UPDATE people.person SET birth_date = NULL, adult_said = false WHERE first_name = 'Ada'",
        "UPDATE members.app SET ended_at = now()",
    ] {
        let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
        let (headers, code) = ([("cookie", cookie.as_str())], w.code(&attempt).await.unwrap());
        let mut tx = w.app.pool.begin().await.unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        let fields = [("attempt", attempt.as_str()), ("code", code.as_str())];
        let (answer, _) = tokio::join!(w.form("/v1/oauth/code", &headers, &fields), async {
            held_up(&w.app.pool).await;
            tx.commit().await.unwrap();
        });
        assert_eq!(answer.status, 400, "{sql}: {}", answer.text);
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM members.session").fetch_one(&w.app.pool).await.unwrap(), 0, "{sql}");
        for undo in [
            "UPDATE people.person_contact SET ended_at = NULL, is_primary = true WHERE lower(value) = 'ada@example.com'",
            "UPDATE people.person SET status = 'active', birth_date = '1980-02-03', adult_said = NULL WHERE first_name = 'Ada'",
            "UPDATE members.app SET ended_at = NULL",
            "DELETE FROM members.rate",
        ] {
            sqlx::query(undo).execute(&w.app.pool).await.unwrap();
        }
    }
    // What the app may ask for is read again at the end, so nobody gets more than it may have by then.
    let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
    let code = w.code(&attempt).await.unwrap();
    sqlx::query("UPDATE members.app SET scopes = ARRAY['profile']").execute(&w.app.pool).await.unwrap();
    let back = w.form("/v1/oauth/code", &[("cookie", &cookie)], &[("attempt", &attempt), ("code", &code)]).await;
    assert_eq!(w.trade(&back).await.body["scope"], "profile");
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sign_in_ends_with_what_it_stood_on(pool: PgPool) {
    let w = World::new(pool).await;
    let run = async |sql: &str| {
        sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).execute(&w.app.pool).await.unwrap();
    };
    run("ALTER TABLE people.person ADD COLUMN IF NOT EXISTS merged_into uuid").await;
    run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'ada.work@example.com' FROM people.person WHERE first_name = 'Ada'").await;
    let sign_in = async |email: &str| {
        run("DELETE FROM members.rate").await;
        w.sign_in(email, &[]).await
    };
    let stands = async |t: &Value| w.me(t, "GET", "/v1/me", None).await.status == 200;
    let id = async |name: &str| w.person(name).await.to_string();
    let (ada, cal, ben, eve) = (id("Ada").await, id("Cal").await, id("Ben").await, id("Eve").await);
    let email = "lower(value) = 'ada@example.com'";
    let tie = format!("from_person_id = '{ada}' AND to_person_id = '{ben}'");
    let ends = [
        (
            "email_ended",
            format!("UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE {email}"),
            "UPDATE people.person_contact SET ended_at = NULL, is_primary = true WHERE value ILIKE 'ada@example.com'".to_string(),
        ),
        (
            "email_ended",
            format!("UPDATE people.person_contact SET value = 'ada.new@example.com' WHERE {email}"),
            "UPDATE people.person_contact SET value = 'ada@example.com' WHERE value = 'ada.new@example.com'".into(),
        ),
        (
            "email_ended",
            format!("UPDATE people.person_contact SET person_id = '{cal}', is_primary = false WHERE {email}"),
            format!("UPDATE people.person_contact SET person_id = '{ada}', is_primary = true WHERE {email}"),
        ),
        (
            "person_closed",
            format!("UPDATE people.person SET status = 'closed' WHERE id = '{ada}'"),
            format!("UPDATE people.person SET status = 'active' WHERE id = '{ada}'"),
        ),
        // The record that goes and the one that is kept.
        (
            "person_merged",
            format!("UPDATE people.person SET merged_into = '{cal}', status = 'closed' WHERE id = '{ada}'"),
            format!("UPDATE people.person SET merged_into = NULL, status = 'active' WHERE id = '{ada}'"),
        ),
        (
            "person_merged",
            format!("UPDATE people.person SET merged_into = '{ada}', status = 'closed' WHERE id = '{cal}'"),
            format!("UPDATE people.person SET merged_into = NULL, status = 'active' WHERE id = '{cal}'"),
        ),
    ];
    let other = sign_in("gus@example.com").await;
    for (why, sql, undo) in ends {
        let token = sign_in("ada@example.com").await;
        // In the same transaction: undone together, saved together.
        let mut tx = w.app.pool.begin().await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(sql.clone())).execute(&mut *tx).await.unwrap();
        assert!(stands(&token).await, "{sql}");
        tx.rollback().await.unwrap();
        assert!(stands(&token).await, "{sql}");
        run(&sql).await;
        assert_eq!((stands(&token).await, w.refresh(&token).await.status), (false, 400), "{sql}");
        // Putting it back does not bring the sign-in back.
        run(&undo).await;
        assert_eq!((stands(&token).await, w.refresh(&token).await.status), (false, 400), "{undo}");
        let said: String = sqlx::query_scalar("SELECT ended_why FROM members.session WHERE person_id = $1::uuid ORDER BY id DESC LIMIT 1")
            .bind(&ada)
            .fetch_one(&w.app.pool)
            .await
            .unwrap();
        assert_eq!(said, why, "{sql}");
    }
    assert!(stands(&other).await);

    // What it did not stand on ends nothing.
    let token = sign_in("ada@example.com").await;
    for sql in [
        "UPDATE people.person_contact SET value = 'ADA@example.com', label = 'home' WHERE lower(value) = 'ada@example.com'".to_string(),
        "UPDATE people.person_contact SET ended_at = now() WHERE value = 'ada.work@example.com'".into(),
        "UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE kind = 'phone'".into(),
        format!("UPDATE people.person SET preferred_name = 'Addie', version = version + 1 WHERE id = '{ada}'"),
        format!("UPDATE people.relationship SET rights = rights || '{{pick_up}}'::text[], ends_on = platform.today(NULL) + 1 WHERE {tie}"),
    ] {
        run(&sql).await;
        assert!(stands(&token).await, "{sql}");
    }

    // Losing a right over a child ends that at once, and leaves the adult signed in for the others.
    run("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ('00000000-0000-7000-8000-0000000000b2', 'Bo', 'Moss', current_date - 3000)")
        .await;
    run(&format!(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES (gen_random_uuid(), '{ada}', '00000000-0000-7000-8000-0000000000b2', 'guardian', '{{view,book_for}}')"
    ))
    .await;
    let children = async || {
        let me = w.me(&token, "GET", "/v1/me/household", None).await;
        assert_eq!(me.status, 200);
        me.body.as_array().unwrap().iter().map(|c| c["first_name"].as_str().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>()
    };
    let names = |all: &[&str]| all.iter().map(|n| n.to_string()).collect::<std::collections::BTreeSet<_>>();
    let (both, one) = (names(&["Ben", "Bo", "Fay"]), names(&["Bo", "Fay"]));
    for (sql, undo) in [
        (format!("UPDATE people.relationship SET rights = '{{}}' WHERE {tie}"), format!("UPDATE people.relationship SET rights = '{{view}}' WHERE {tie}")),
        (
            format!("UPDATE people.relationship SET ends_on = platform.today(NULL) - 1 WHERE {tie}"),
            format!("UPDATE people.relationship SET ends_on = NULL WHERE {tie}"),
        ),
        (
            format!("UPDATE people.relationship SET from_person_id = '{eve}' WHERE {tie}"),
            format!("UPDATE people.relationship SET from_person_id = '{ada}' WHERE from_person_id = '{eve}' AND to_person_id = '{ben}'"),
        ),
    ] {
        assert_eq!(children().await, both, "{sql}");
        run(&sql).await;
        assert_eq!(children().await, one, "{sql}");
        run(&undo).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_repeat_shows_nothing_of_a_child_whose_right_ended(pool: PgPool) {
    let w = World::new(pool).await;
    let ben = w.person("Ben").await;
    let class = w.class("open").await;
    let send = async |t: &Value, method: &str, path: &str, body: Option<Value>| {
        let bearer = format!("Bearer {}", t["access_token"].as_str().unwrap());
        let headers = [("authorization", bearer.as_str()), ("idempotency-key", method)];
        w.call(method, path, &headers, body.map(|b| ("application/json", b.to_string()))).await
    };
    let ask = json!({ "class_id": class, "person_id": ben });
    let ada = w.sign_in("ada@example.com", &[]).await;
    let made = send(&ada, "POST", "/v1/me/bookings", Some(ask.clone())).await;
    let again = send(&ada, "POST", "/v1/me/bookings", Some(ask.clone())).await;
    assert_eq!((made.status, again.status, &made.body), (201, 201, &again.body), "{}", made.text);
    let booking = format!("/v1/me/bookings/{}", made.body["id"].as_str().unwrap());
    let gone = send(&ada, "DELETE", &booking, None).await;
    assert_eq!((gone.status, send(&ada, "DELETE", &booking, None).await.text), (200, gone.text));

    sqlx::query("UPDATE people.relationship SET rights = '{view}' WHERE to_person_id = $1").bind(ben).execute(&w.app.pool).await.unwrap();
    let ada = w.sign_in("ada@example.com", &[]).await;
    for (method, path, body) in [("POST", "/v1/me/bookings", Some(ask)), ("DELETE", booking.as_str(), None)] {
        let r = send(&ada, method, path, body).await;
        assert_eq!(r.status, 404, "{method}: {}", r.text);
        assert!(!r.text.contains("Ben"));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_block_on_signing_in_keeps_a_member_out(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let block = json!({ "scope": ["sign_in"], "reason": "SECRET NOTE" });
    let staff = with_key(&w.app, &["people.read", "people.write"]).await;
    let made = staff.send("POST", &format!("/v1/people/{}/blocks", w.person("Ada").await), Some(block)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    assert_eq!(w.me(&ada, "GET", "/v1/me", None).await.status, 401);
    assert_eq!(w.refresh(&ada).await.status, 400);
    // The app takes new people, and someone who was stopped is not one.
    let (cookie, attempt, _) = w.ask_code("ada@example.com", &[]).await;
    assert_eq!(w.code(&attempt).await, None, "nothing is sent to somebody who is kept out");
    let headers = [("cookie", cookie.as_str())];
    let new = [("attempt", attempt.as_str()), ("first_name", "Adele"), ("last_name", "Moss"), ("birth_date", "1980-02-03")];
    let no = w.form("/v1/oauth/person", &headers, &new).await;
    assert_eq!((no.status, no.text.contains("SECRET")), (400, false));
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person WHERE first_name = 'Adele'").fetch_one(&w.app.pool).await.unwrap(), 0);
    sqlx::query("UPDATE people.block SET lifted_at = now(), lifted_by = '{}'").execute(&w.app.pool).await.unwrap();
    w.sign_in("ada@example.com", &[]).await["access_token"].as_str().unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_of_another_club_cannot_tell_that_a_member_exists(pool: PgPool) {
    let w = World::new(pool).await;
    w.sign_in("ada@example.com", &[]).await;
    let ada = w.person("Ada").await;
    sqlx::query("UPDATE people.person SET home_club_id = $1, birth_date = NULL, adult_said = true WHERE id = $2")
        .bind(w.club)
        .bind(ada)
        .execute(&w.app.pool)
        .await
        .unwrap();
    let south = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater South', 'America/New_York', 'USD', 'US')")
        .bind(south)
        .execute(&w.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Looks after members', '{people.read,people.write}')")
        .execute(&w.app.pool)
        .await
        .unwrap();
    let there = Browser::staff(&w.app, "grace@example.com", &[("Looks after members", Some(vec![south]))]).await;
    let ask = async |b: &Browser, id: Uuid| {
        [
            b.get(&format!("/v1/people/{id}/sign-ins")).await,
            b.send("PUT", &format!("/v1/people/{id}/adult"), None, Some(json!({ "adult": true, "how": "Saw a card" }))).await,
            b.send("DELETE", &format!("/v1/people/{id}/sign-ins"), None, None).await,
        ]
    };
    for (theirs, missing) in ask(&there, ada).await.iter().zip(&ask(&there, Uuid::now_v7()).await) {
        assert_eq!((theirs.status.as_u16(), &theirs.body), (404, &missing.body));
    }
    let here = Browser::staff(&w.app, "hugo@example.com", &[("Looks after members", Some(vec![w.club]))]).await;
    let [signed_in, said, out] = ask(&here, ada).await;
    assert_eq!((signed_in.body.as_array().unwrap().len(), said.status.as_u16(), out.status.as_u16()), (1, 200, 204), "{}", said.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_sign_a_member_out_everywhere(pool: PgPool) {
    let w = World::new(pool).await;
    let (one, two, eve) = (w.sign_in("ada@example.com", &[]).await, w.sign_in("ada@example.com", &[]).await, w.sign_in("eve@example.com", &[]).await);
    let path = format!("/v1/people/{}/sign-ins", w.person("Ada").await);
    let (reads, writes) = (with_key(&w.app, &["people.read"]).await, with_key(&w.app, &["people.write"]).await);
    let list = reads.get(&path).await;
    assert_eq!((list.status.as_u16(), list.body.as_array().unwrap().len(), &list.body[0]["app"]), (200, 2, &json!("Tidewater website")));
    assert_eq!((writes.get(&path).await.status.as_u16(), reads.send("DELETE", &path, None).await.status.as_u16()), (403, 403));
    assert_eq!(w.me(&one, "GET", "/v1/me", None).await.status, 200);

    assert_eq!(writes.send("DELETE", &path, None).await.status, 204);
    for token in [&one, &two] {
        assert_eq!((w.me(token, "GET", "/v1/me", None).await.status, w.refresh(token).await.status), (401, 400));
    }
    assert_eq!(w.me(&eve, "GET", "/v1/me", None).await.status, 200);
    assert_eq!(reads.get(&path).await.body, json!([]));
    let logged: Value =
        sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'member.signed_out_everywhere'").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(logged, json!({ "count": 2 }));
    // Nothing to end is no change, and nobody is not found.
    assert_eq!(writes.send("DELETE", &path, None).await.status, 204);
    let nobody = format!("/v1/people/{}/sign-ins", Uuid::now_v7());
    assert_eq!((writes.send("DELETE", &nobody, None).await.status.as_u16(), reads.get(&nobody).await.status.as_u16()), (404, 404));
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
    sqlx::query("UPDATE people.person SET birth_date = (now() AT TIME ZONE 'America/New_York')::date - interval '18 years' WHERE id = $1")
        .bind(ben)
        .execute(&w.app.pool)
        .await
        .unwrap();
    assert_eq!(w.me(&ada, "GET", &format!("/v1/me/bookings?person_id={ben}"), None).await.status, 404);
    assert!(!w.me(&ada, "GET", "/v1/me/bookings", None).await.text.contains(&ben.to_string()));
}

/// The two zones are 25 hours apart, so it is never the same day in both.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_eighteenth_birthday_begins_at_midnight_in_the_club(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let ben = w.person("Ben").await;
    let mut clubs = Vec::new();
    for zone in ["Pacific/Kiritimati", "Pacific/Pago_Pago"] {
        clubs.push(Uuid::now_v7());
        sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, $2, $2, 'USD', 'US')")
            .bind(clubs.last())
            .bind(zone)
            .execute(&w.app.pool)
            .await
            .unwrap();
    }
    // Ben turns 18 today in Kiritimati, where the day begins first.
    sqlx::query("UPDATE people.person SET birth_date = (now() AT TIME ZONE 'Pacific/Kiritimati')::date - interval '18 years' WHERE id = $1")
        .bind(ben)
        .execute(&w.app.pool)
        .await
        .unwrap();
    for (home, child) in [(Some(clubs[0]), false), (Some(clubs[1]), true), (None, true)] {
        sqlx::query("UPDATE people.person SET home_club_id = $1 WHERE id = $2").bind(home).bind(ben).execute(&w.app.pool).await.unwrap();
        let household = w.me(&ada, "GET", "/v1/me/household", None).await;
        assert_eq!((household.status, household.text.contains(&ben.to_string())), (200, child), "{home:?}");
        // The moment itself, for whoever has to know it ahead.
        let (adult, by_the_moment): (bool, bool) =
            sqlx::query_as("SELECT adult, adult_from <= now() FROM people.adult_now WHERE person_id = $1").bind(ben).fetch_one(&w.app.pool).await.unwrap();
        assert_eq!((adult, by_the_moment), (!child, !child), "{home:?}");
    }
    let days: Vec<String> = sqlx::query_scalar("SELECT people.adult_on(d)::text FROM unnest(ARRAY['2004-02-28', '2004-02-29', '2004-03-01', '2004-12-31']::date[]) WITH ORDINALITY AS x(d, n) ORDER BY n")
        .fetch_all(&w.app.pool)
        .await
        .unwrap();
    assert_eq!(days, ["2022-02-28", "2022-03-01", "2022-03-01", "2022-12-31"]);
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
    assert!(!seen.text.contains(":28900") && !seen.text.contains(":12900"));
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
    // Chosen before anything is booked, since two bookings can fill the first.
    let (class, full) = (w.class("open").await, w.class("waitlist").await);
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
async fn a_member_moves_no_money_without_a_key_and_none_twice(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let bearer = format!("Bearer {}", ada["access_token"].as_str().unwrap());
    let plans = w.public(&format!("/v1/public/plans?club_id={}", w.club)).await.body;
    let join = json!({ "plan_id": plans[0]["id"], "club_id": w.club, "return_url": format!("{SITE}/welcome") }).to_string();
    let of_members: Vec<_> = harbor::change::NEEDS_KEY.iter().filter(|r| r.1.starts_with("/v1/me/")).collect();
    assert_eq!(of_members.len(), 3);
    for (method, path) in of_members {
        let path = path.replace("{id}", &Uuid::now_v7().to_string());
        let without = w.call(method, &path, &[("authorization", &bearer)], Some(("application/json", join.clone()))).await;
        assert_eq!((without.status, without.body["type"].as_str()), (400, Some("key_needed")), "{path}");
        assert_eq!(w.call(method, &path, &[], Some(("application/json", join.clone()))).await.status, 401, "{path}");
    }
    let ask = async || {
        w.call("POST", "/v1/me/memberships", &[("authorization", &bearer), ("idempotency-key", "join")], Some(("application/json", join.clone()))).await
    };
    // The second one is asked while the first is still being answered.
    let (one, two) = tokio::join!(ask(), ask());
    assert_eq!((one.status, two.status, &one.text), (201, 201, &two.text));
    // The same page to pay on as well, so nobody pays on two.
    assert!(ask().await.body["pay_url"].is_string());
    let joined: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'membership.joined' AND actor->>'kind' = 'member'")
        .fetch_one(&w.app.pool)
        .await
        .unwrap();
    assert_eq!(joined, 1);
}

/// The demo and an install answer a member with the same functions. One address more on either side is named here.
#[test]
fn the_demo_and_an_install_have_the_same_routes_for_a_member() {
    // A card in the demo is invented, and nobody signs in there or joins alone. In an install a card is typed on the provider's page.
    const ONLY_DEMO: [&str; 3] = ["/card", "/payments", "/{*rest}"];
    const ONLY_INSTALL: [&str; 7] = ["/entry-cards", "/identity", "/memberships/quote", "/payment-pages", "/sessions", "/sessions/{id}", "/visits"];
    let install: BTreeSet<String> = described()
        .into_iter()
        .filter_map(|r| {
            r.path.strip_prefix("/v1/me").filter(|p| p.is_empty() || p.starts_with('/')).map(|p| p.replace(common::NOBODY, "{id}").replace("/320", "/{width}"))
        })
        .collect();
    let demo: BTreeSet<String> =
        include_str!("../src/hosted/member.rs").split(".route(\"/v1/demo/me").skip(1).map(|r| r.split('"').next().unwrap().to_string()).collect();
    assert!(demo.len() > 15, "{demo:?}");
    let only = |a: &BTreeSet<String>, b: &BTreeSet<String>| a.difference(b).cloned().collect::<Vec<_>>();
    assert_eq!(only(&demo, &install), ONLY_DEMO);
    assert_eq!(only(&install, &demo), ONLY_INSTALL);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_reads_their_own_things(pool: PgPool) {
    let mut w = World::new(pool).await;
    w.parts = Arc::new(harbor::developer::mine::Mine);
    let ada = w.sign_in("ada@example.com", &[]).await;
    let (classes, hours) = (format!("/classes?club_id={}", w.club), format!("/clubs/{}/today", w.club));
    let all = [
        ("/entry-code", "entry"),
        ("/messages", "profile"),
        ("/message-choices", "profile"),
        ("/clubs", "bookings"),
        (classes.as_str(), "bookings"),
        ("/bookings", "bookings"),
        ("/usual-classes", "bookings"),
        (hours.as_str(), "bookings"),
        ("/documents", "documents"),
        ("/documents/signed", "documents"),
        ("/receipts", "billing"),
    ];
    for (path, _) in all {
        let r = w.me(&ada, "GET", &format!("/v1/me{path}"), None).await;
        assert_eq!(r.status, 200, "{path}: {}", r.text);
        no_secrets(&r.text);
    }
    let code = w.me(&ada, "GET", "/v1/me/entry-code", None).await;
    assert_eq!(code.headers["cache-control"], "no-store");
    assert!(code.body["code"].as_str().is_some_and(|c| c.starts_with("HB1")), "{}", code.text);
    assert_eq!(w.me(&ada, "GET", "/v1/me/clubs", None).await.body[0]["id"], json!(w.club));
    for path in [
        format!("/receipts/{}", Uuid::now_v7()),
        format!("/receipts/{}/file", Uuid::now_v7()),
        format!("/documents/{}/file", Uuid::now_v7()),
        format!("/classes?club_id={}", Uuid::now_v7()),
        format!("/clubs/{}/today", Uuid::now_v7()),
        format!("/classes/{}/cover", Uuid::now_v7()),
    ] {
        assert_eq!(w.me(&ada, "GET", &format!("/v1/me{path}"), None).await.status, 404, "{path}");
    }

    // A sign-in that was not given something gets nothing of it, and an app for other clubs sees none of this one.
    let ask = async |scopes: &[&str], clubs: Option<Vec<Uuid>>, path: &str| {
        sqlx::query("UPDATE members.session SET scopes = $1").bind(scopes).execute(&w.app.pool).await.unwrap();
        sqlx::query("UPDATE members.app SET clubs = $1").bind(clubs).execute(&w.app.pool).await.unwrap();
        w.me(&ada, "GET", &format!("/v1/me{path}"), None).await
    };
    for (path, scope) in all {
        let others: Vec<&str> = ["profile", "bookings", "documents", "billing", "membership", "entry"].into_iter().filter(|s| *s != scope).collect();
        assert_eq!(ask(&others, None, path).await.body["type"], "scope_needed", "{path}");
    }
    let elsewhere = Some(vec![Uuid::now_v7()]);
    assert_eq!(ask(&["bookings"], elsewhere.clone(), "/clubs").await.body, json!([]));
    assert_eq!(ask(&["bookings"], elsewhere.clone(), &hours).await.status, 404);
    assert_eq!(ask(&["bookings"], elsewhere.clone(), "/usual-classes").await.body, json!([]));
    assert_eq!(ask(&["bookings"], elsewhere, &classes).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_chooses_what_they_are_sent(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    let id = w.person("Ada").await;
    let run = async |sql: String| sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&w.app.pool).await.unwrap();
    let of = |all: &Value, channel: &str, purpose: &str| {
        all["choices"].as_array().unwrap().iter().find(|c| c["channel"] == channel && c["purpose"] == purpose).cloned().unwrap_or(Value::Null)
    };
    let now = async || w.me(&ada, "GET", "/v1/me/message-choices", None).await.body;
    let say = async |channel: &str, purpose: &str, agreed: bool| {
        w.me(&ada, "PUT", "/v1/me/message-choices", Some(json!({ "channel": channel, "purpose": purpose, "agreed": agreed }))).await
    };
    let kept = async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM messages.consent").fetch_one(&w.app.pool).await.unwrap();

    // Nobody was asked: email about the membership comes, and news does not. Texts are not spoken of where none are sent.
    let first = now().await;
    assert_eq!(first["choices"].as_array().unwrap().len(), 2, "{first}");
    let (ours, news) = (of(&first, "email", "service"), of(&first, "email", "news"));
    assert_eq!((&ours["agreed"], &ours["may_change"], &ours["said"]), (&json!(true), &json!(false), &Value::Null));
    assert_eq!((&news["agreed"], &news["may_change"], &news["said"]), (&json!(false), &json!(true), &Value::Null));
    assert!(news["address"].as_str().unwrap().eq_ignore_ascii_case("ada@example.com"));
    let no = say("email", "service", false).await;
    assert_eq!((no.status, no.body["detail"].as_str()), (422, Some("We always email you about your membership, payments and cancelled classes.")));
    assert_eq!(say("sms", "service", true).await.status, 422);
    assert_eq!(say("post", "news", true).await.status, 422);
    assert_eq!(kept().await, 0, "what is refused is not written down");

    // A yes is written once, to the record that staff read, with the member as who said it.
    for _ in 0..2 {
        let yes = say("email", "news", true).await;
        assert_eq!(yes.status, 200, "{}", yes.text);
        let news = of(&yes.body, "email", "news");
        assert_eq!((&news["agreed"], &news["said"]), (&json!(true), &json!("you")));
    }
    let (person, how, by): (Uuid, String, Value) = sqlx::query_as("SELECT person_id, how, actor FROM messages.consent").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!((person, how.as_str(), by["kind"].as_str()), (id, "Chose it on the members' pages", Some("member")));
    let noted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'consent.given' AND person_id = $1 AND actor ->> 'kind' = 'member'")
            .bind(id)
            .fetch_one(&w.app.pool)
            .await
            .unwrap();
    assert_eq!(noted, 1);

    // A no that staff wrote down stays, and is the member's to turn round. After that it is as for everybody.
    run(format!("INSERT INTO messages.consent (id, person_id, channel, purpose, agreed, how, actor) VALUES ('{}', '{id}', 'email', 'service', false, 'Told staff', '{{\"kind\": \"staff\"}}')", Uuid::now_v7())).await;
    let told = of(&now().await, "email", "service");
    assert_eq!((&told["agreed"], &told["may_change"], &told["said"]), (&json!(false), &json!(true), &json!("club")));
    let back = of(&say("email", "service", true).await.body, "email", "service");
    assert_eq!((&back["agreed"], &back["may_change"]), (&json!(true), &json!(false)));

    // Texts need a yes, a phone, and that they were not stopped from the phone. Turning one off always works.
    run("INSERT INTO messages.adapter (id, name, kind, channel) VALUES (gen_random_uuid(), 'Texts', 'webhook', 'sms')".into()).await;
    let texts = now().await;
    assert_eq!((&of(&texts, "sms", "service")["agreed"], &of(&texts, "sms", "news")["agreed"]), (&json!(false), &json!(false)));
    assert_eq!(say("sms", "service", true).await.status, 200);
    let phone = of(&texts, "sms", "service")["address"].as_str().unwrap().to_string();
    run(format!("INSERT INTO messages.address_stop (id, channel, address, why) VALUES (gen_random_uuid(), 'sms', '{phone}', 'asked')")).await;
    assert_eq!(of(&now().await, "sms", "service")["stopped"], "asked");
    assert_eq!(say("sms", "service", false).await.status, 200);
    let stopped = say("sms", "service", true).await;
    assert_eq!(stopped.status, 409, "{}", stopped.text);
    assert!(stopped.body["detail"].as_str().unwrap().contains("START"), "{}", stopped.text);
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM messages.address_stop WHERE lifted_at IS NULL").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(open, 1, "a choice does not open a stopped number");
    run("UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE kind = 'phone'".into()).await;
    let none = say("sms", "news", true).await;
    assert_eq!((none.status, none.body["detail"].as_str()), (409, Some("Add a phone number to your details first.")));

    // A language is one the club has a text in, or its own.
    let speak = async |language: Value| w.me(&ada, "PUT", "/v1/me/language", Some(json!({ "language": language }))).await;
    assert_eq!(first["languages"], json!(["en"]));
    assert_eq!(speak(json!("es")).await.status, 422);
    run("INSERT INTO messages.text_version (id, kind, language, number, text, published_at) VALUES (gen_random_uuid(), 'welcome', 'es', 1, '{}', now())".into()).await;
    assert_eq!(now().await["languages"], json!(["en", "es"]));
    assert_eq!(speak(json!("es")).await.body["language"], "es");
    assert_eq!(speak(Value::Null).await.body["language"], Value::Null);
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

/// Publishes a version of a record, and gives back the record.
async fn publish(w: &World, item: Option<Uuid>, kind: &str, starts_on: Option<chrono::NaiveDate>, body: Value) -> Uuid {
    let item = item.unwrap_or_else(Uuid::now_v7);
    sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2) ON CONFLICT (id) DO NOTHING").bind(item).bind(kind).execute(&w.app.pool).await.unwrap();
    let clubs: Vec<Uuid> = body["clubs"].as_array().into_iter().flatten().map(|c| c.as_str().unwrap().parse().unwrap()).collect();
    sqlx::query(
        "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
         VALUES ($1, $2, coalesce((SELECT max(number) FROM catalog.version WHERE item_id = $2), 0) + 1, 'Title', $3, $4, $5, 'import', '[]', '{}')",
    )
    .bind(Uuid::now_v7())
    .bind(item)
    .bind(body)
    .bind(clubs)
    .bind(starts_on)
    .execute(&w.app.pool)
    .await
    .unwrap();
    item
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_plans_are_the_ones_published(pool: PgPool) {
    let mut w = World::new(pool).await;
    let path = format!("/v1/public/plans?club_id={}", w.club);
    let family: Uuid = sqlx::query_scalar("SELECT id FROM catalog.plan WHERE name = 'Family'").fetch_one(&w.app.pool).await.unwrap();
    let mut db = w.app.pool.acquire().await.unwrap();
    let today = harbor::db::today(&mut db, Some(w.club)).await.unwrap();
    let find = |all: &Value, id: Uuid| all.as_array().unwrap().iter().find(|p| p["id"] == json!(id)).cloned();
    w.parts = Arc::new(harbor::developer::mine::Mine);

    // Without a price it is shown, and nobody is told one.
    let all = w.public(&path).await;
    assert_eq!((all.status, all.body.as_array().unwrap().len()), (200, 2), "{}", all.text);
    let one = find(&all.body, family).unwrap();
    assert_eq!((&one["price"], &one["can_join"]), (&Value::Null, &json!(false)));
    assert_eq!((&one["name"], &one["people_covered"], &one["commitment_months"], &one["notice_days"]), (&json!("Family"), &json!(5), &json!(12), &json!(30)));

    let usd = |n: i64| json!({ "amount_minor": n, "currency": "USD" });
    publish(&w, None, "price", None, json!({ "product": family, "amount": usd(30_000) })).await;
    publish(&w, None, "price", None, json!({ "product": family, "amount": usd(28_900), "clubs": [w.club] })).await;
    publish(&w, None, "offer", None, json!({ "name": "For older people", "change": "percent", "percent": 50, "min_age": 65 })).await;
    publish(&w, None, "entitlement", None, json!({ "name": "Pool and gym, any time", "products": [family], "allows": "enter" })).await;
    let terms = json!({ "name": "Whole family", "billing_cadence": "monthly", "people_covered": 6, "join_online": true, "staff_note": "SECRET NOTE" });
    publish(&w, Some(family), "plan", Some(today + chrono::Days::new(1)), terms.clone()).await;
    let far =
        publish(&w, None, "plan", None, json!({ "name": "Elsewhere", "billing_cadence": "monthly", "people_covered": 1, "clubs": [Uuid::now_v7()] })).await;

    // What begins tomorrow, and what is sold at another club, is not there today.
    let all = w.public(&path).await;
    let one = find(&all.body, family).unwrap();
    assert_eq!((&one["name"], &one["price"], &one["includes"]), (&json!("Family"), &usd(28_900), &json!(["Pool and gym, any time"])));
    assert!(find(&all.body, far).is_none());
    assert_eq!(one["can_join"], false, "joining is not answered here");

    let on_sale = async |db: &mut sqlx::PgConnection, on| serde_json::to_value(harbor::developer::shelf::on_sale(db, w.club, on).await.unwrap()).unwrap();
    assert_eq!(find(&on_sale(&mut db, today).await, family).unwrap()["can_join"], true);
    let next = on_sale(&mut db, today + chrono::Days::new(1)).await;
    let one = find(&next, family).unwrap();
    assert_eq!((&one["name"], &one["people_covered"], &one["commitment_months"]), (&json!("Whole family"), &json!(6), &Value::Null));
    no_secrets(&next.to_string());

    // The club takes it off its website for joining from the day after.
    let mut desk_only = terms;
    desk_only["join_online"] = json!(false);
    publish(&w, Some(family), "plan", Some(today + chrono::Days::new(2)), desk_only.clone()).await;
    assert_eq!(find(&on_sale(&mut db, today + chrono::Days::new(2)).await, family).unwrap()["can_join"], false);

    // A club with terms of its own shows those, and what it leaves empty is as everywhere.
    (desk_only["notice_days"], desk_only["commitment_months"]) = (json!(30), json!(12));
    desk_only["at_clubs"] = json!([{ "clubs": [Uuid::now_v7()], "notice_days": 60 }, { "clubs": [w.club], "notice_days": 14 }]);
    publish(&w, Some(family), "plan", Some(today + chrono::Days::new(3)), desk_only).await;
    let one = find(&on_sale(&mut db, today + chrono::Days::new(3)).await, family).unwrap();
    assert_eq!((&one["notice_days"], &one["commitment_months"]), (&json!(14), &json!(12)));
}

// ---------------------------------------------------------- apps and the reference

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_look_after_apps(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", &[]).await;
    assert_eq!(with_key(&w.app, &["people.read", "people.write"]).await.get("/v1/apps").await.status, 403);
    // A key can look, and never decides who comes in.
    let key = with_key(&w.app, &["settings.manage"]).await;
    let all = key.get("/v1/apps").await.body;
    assert_eq!((all[0]["signed_in"].as_i64(), all[0]["version"].as_i64()), (Some(1), Some(1)));
    let path = format!("/v1/apps/{}", w.id);
    let less = json!({ "name": "Website", "origins": [SITE], "redirects": [BACK], "scopes": ["profile"] });
    let key = key.with("if-match", "\"1\"");
    for (method, path, body) in [("POST", "/v1/apps", Some(less.clone())), ("PUT", path.as_str(), Some(less.clone())), ("DELETE", path.as_str(), None)] {
        assert_eq!(key.send(method, path, body).await.status, 403, "{method}");
    }
    let staff = w.admin().await;
    assert_eq!(staff.send("PUT", &path, None, Some(less.clone())).await.status, 428);
    assert_eq!(staff.send("PUT", &path, Some(1), Some(less.clone())).await.status, 200);
    assert_eq!(staff.send("PUT", &path, Some(1), Some(less.clone())).await.status, 412);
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
        assert_eq!(staff.post("/v1/apps", bad.clone()).await.status, 422, "{bad}");
    }
    // Where members come back to is where their sign-in goes, so it takes a fresh proof of who is asking.
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '1 hour'").execute(&w.app.pool).await.unwrap();
    for r in [staff.post("/v1/apps", less.clone()).await, staff.send("PUT", &path, Some(2), Some(less)).await] {
        assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("prove_again")));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_description_is_complete_and_the_reference_has_every_route(pool: PgPool) {
    let w = World::new(pool).await;
    let spec = w.call("GET", "/v1/openapi.json", &[("origin", "https://anywhere.example")], None).await;
    assert_eq!(spec.headers["access-control-allow-origin"], "*");
    let first = w.call("GET", "/v1/reference", &[], None).await.text;
    let mut pages = String::new();
    for part in first.split("href=\"/v1/reference?part=").skip(1).map(|p| p.split('"').next().unwrap()) {
        let page = w.call("GET", &format!("/v1/reference?part={part}"), &[], None).await;
        assert!(page.status == 200 && page.text.contains("aria-current=\"page\""), "{part}");
        assert!(page.text.len() < 1_000_000, "{part} is {} long, which is slow to open", page.text.len());
        pages.push_str(&page.text);
    }
    assert!(first.contains("id=\"start\"") && !first.contains("id=\"findPeople\"") && first.len() < 1_000_000);
    assert!(!first.contains("id=\"bookClass\"") && !pages.contains("id=\"bookClass\""), "what no server answers is not described");
    pages.push_str(&first);
    assert!(!pages.contains("<script") && !pages.contains("src=\"http"));
    assert_eq!(w.call("GET", "/v1/reference?part=nothing", &[], None).await.status, 404);
    for (path, item) in spec.body["paths"].as_object().unwrap() {
        for (method, o) in item.as_object().unwrap() {
            let at = format!("{method} {path}");
            let id = o["operationId"].as_str().unwrap_or_else(|| panic!("{at} has no operationId"));
            assert!(o["summary"].as_str().is_some_and(|s| !s.is_empty()), "{at} has no summary");
            assert!(o["security"].is_array(), "{at} does not say who may call it");
            assert!(pages.contains(&format!("id=\"{id}\"")), "{at} is not in the reference");
            for (code, r) in o["responses"].as_object().unwrap() {
                assert!(r["description"].as_str().is_some_and(|d| !d.is_empty()), "{at} {code} has no description");
            }
        }
    }
    for file in ["page.css", "inter-latin.woff2", "inter-latin-ext.woff2"] {
        assert_eq!(w.call("GET", &format!("/v1/pages/{file}"), &[], None).await.status, 200, "{file}");
    }
}
