//! The member's side of the demo: one invented member in each copy, who reaches nothing of the staff, nobody else's
//! things and no other copy. No install that is not the demo has any of it.
#![allow(clippy::unwrap_used)]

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
        self.ask_with(method, path, body, token, &[]).await
    }
    async fn ask_with(&mut self, method: &str, path: &str, body: Option<Value>, token: Option<&str>, more: &[(&str, String)]) -> Reply {
        let mut r = Request::builder().method(method).uri(path).header("x-harbor-request", "1").header("content-type", "application/json");
        if !self.cookies.is_empty() {
            r = r.header(header::COOKIE, self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; "));
        }
        if path.starts_with("/v1/invoices") {
            r = r.header("idempotency-key", Uuid::now_v7().to_string());
        }
        for (name, value) in more {
            r = r.header(*name, value);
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
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        reply.body
    }
    async fn mine(&mut self, method: &str, path: &str, body: Value) -> Reply {
        let token = self.token.clone();
        self.ask(method, &format!("/v1/demo/me{path}"), (!body.is_null()).then_some(body), token.as_deref()).await
    }
    /// The member changes their own details, as they were at this version.
    async fn change(&mut self, version: &Value, body: Value) -> Reply {
        let token = self.token.clone();
        let more = [("if-match", format!("\"{version}\"")), ("idempotency-key", Uuid::now_v7().to_string())];
        self.ask_with("PATCH", "/v1/demo/me", Some(body), token.as_deref(), &more).await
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

/// Not a class about to start, whose booking or waitlist closes while the test looks at it.
fn later(class: &Value) -> bool {
    let starts: chrono::DateTime<chrono::Utc> = class["starts_at"].as_str().unwrap().parse().unwrap();
    starts > chrono::Utc::now() + chrono::Duration::hours(26)
}

fn uuid(v: &Value) -> Uuid {
    v.as_str().unwrap().parse().unwrap()
}

/// Every address of the member's side, with a method that it answers.
fn everything(some: Uuid) -> Vec<(&'static str, String)> {
    let mut all: Vec<(&str, String)> = [
        "",
        "/household",
        "/clubs",
        "/bookings",
        "/entry-code",
        "/messages",
        "/documents",
        "/documents/signed",
        "/balance",
        "/receipts",
        "/memberships",
        "/usual-classes",
    ]
    .iter()
    .map(|p| ("GET", (*p).to_string()))
    .collect();
    all.push(("GET", format!("/classes?club_id={some}")));
    all.push(("GET", format!("/classes/{some}/cover")));
    all.push(("GET", format!("/classes/fits?club_id={some}")));
    all.push(("GET", format!("/clubs/{some}/today")));
    all.push(("GET", format!("/look?club_id={some}")));
    all.push(("GET", format!("/images/{some}/800")));
    all.push(("GET", format!("/coach-photos/{some}")));
    all.push(("GET", format!("/documents/{some}/file")));
    all.push(("GET", format!("/receipts/{some}")));
    all.push(("GET", format!("/receipts/{some}/file")));
    all.push(("GET", format!("/memberships/{some}/options")));
    all.push(("DELETE", format!("/bookings/{some}")));
    all.push(("PATCH", String::new()));
    for path in ["/bookings", "/sign-links", "/payments", "/card"] {
        all.push(("POST", path.into()));
    }
    all.push(("POST", format!("/memberships/{some}/changes")));
    all.push(("POST", format!("/memberships/{some}/changes/preview")));
    all
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_other_install_has_a_members_side(pool: PgPool) {
    let main = app(pool);
    demo::fill(&main, 12, false).await.unwrap();
    let (link, _) = harbor::auth::sign_in_link(&main.pool, "ada@example.com", "Ada Moss").await.unwrap();
    let visitor = Client::new(&main).with("x-harbor-request", "1").with("cookie", "harbor-visit=x").with("authorization", "Bearer x");
    assert_eq!(visitor.send("POST", "/v1/session", Some(json!({ "token": link }))).await.status, 204);
    let staff = common::someone(&main, &["people.read"]).await;
    for client in [&visitor, &staff] {
        assert_eq!(client.send("POST", "/v1/demo/member", Some(json!({}))).await.status, 404);
        for (method, path) in everything(Uuid::now_v7()) {
            let reply = client.send(method, &format!("/v1/demo/me{path}"), (method != "GET").then(|| json!({}))).await;
            assert_eq!(reply.status, 404, "{method} {path}: {:?}", reply.body);
        }
    }
    // The page itself says so as well. src/web.rs tests the same without the pages being built.
    for path in ["/my", "/my/", "/my/classes", "/my/sign"] {
        let page = visitor.get(path).await;
        assert_eq!(page.status, 404, "{path}");
        assert!(!String::from_utf8_lossy(&page.bytes).contains("data-demo"), "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_of_the_demo_is_no_staff_and_reaches_no_other_copy(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo).await, Visitor::new(&demo).await);

    // Who has no copy, and who does not say that the page asks, gets nothing.
    let mut nobody = Visitor { demo: demo.clone(), cookies: vec![], token: None };
    assert_eq!(nobody.ask("POST", "/v1/demo/member", Some(json!({})), None).await.status, 401);
    let mut r = Request::builder().method("POST").uri("/v1/demo/member").header(header::COOKIE, format!("harbor-visit={}", a.cookies[0].1));
    r = r.header("content-type", "application/json");
    assert_eq!(front::router(demo.clone()).oneshot(r.body(Body::from("{}")).unwrap()).await.unwrap().status(), 403);

    // Nothing is left in the browser, and the staff stay signed in as they were.
    let before = a.cookies.clone();
    let visit = a.member().await;
    assert!(!visit.headers.contains_key(header::SET_COOKIE));
    assert_eq!(visit.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(a.cookies, before);
    assert_eq!(a.staff("GET", "/v1/session", Value::Null).await.body["name"], "Grace Lin");
    b.member().await;
    let (of_a, of_b) = (a.token.clone().unwrap(), b.token.clone().unwrap());
    assert_ne!(of_a, of_b);
    assert!(!a.cookies.iter().any(|c| c.1 == of_a));

    // The session of a member of staff is not a member's. Neither is another word, or the token of another copy.
    let some = Uuid::now_v7();
    let session = a.cookies.iter().find(|c| c.0 != "harbor-visit").unwrap().1.clone();
    for (method, path) in everything(some) {
        let body = (method != "GET").then(|| json!({}));
        let path = format!("/v1/demo/me{path}");
        for token in [None, Some(session.as_str()), Some("x"), Some(of_b.as_str())] {
            assert_eq!(a.ask(method, &path, body.clone(), token).await.status, 401, "{method} {path} {token:?}");
        }
        assert_eq!(nobody.ask(method, &path, body, Some(&of_a)).await.status, 401, "{method} {path}");
    }

    // The token opens nothing of the staff, and signing in as a member is as closed as everywhere.
    let mut bare = Visitor { demo: demo.clone(), cookies: a.cookies.iter().filter(|c| c.0 == "harbor-visit").cloned().collect(), token: None };
    for path in ["/v1/session", "/v1/people", "/v1/schedule", "/v1/billing", "/v1/me", "/v1/me/bookings", "/v1/public/clubs"] {
        let reply = bare.ask("GET", path, None, Some(&of_a)).await;
        assert!([401, 404].contains(&reply.status.as_u16()), "{path}: {}", reply.status);
        assert_eq!(reply.status == 404, path.starts_with("/v1/me") || path.starts_with("/v1/public"), "{path}");
    }
    let place = a.place(&main).await;
    let kept: i64 =
        sqlx::query_scalar("SELECT (SELECT count(*) FROM members.attempt) + (SELECT count(*) FROM members.session) + (SELECT count(*) FROM members.token)")
            .fetch_one(&place.pool)
            .await
            .unwrap();
    assert_eq!(kept, 0);
    // Joining a plan is not there, so nothing says it is.
    for path in ["/memberships", "/memberships/quote", "/payment-pages", "/sessions", "/nothing"] {
        assert!([404, 405].contains(&a.mine("POST", path, json!({})).await.status.as_u16()), "{path}");
    }

    // What one visitor does is in no other copy. Copies are made from one another, so some bookings have the same id in both.
    let ids = |all: &Value| all["bookings"].as_array().unwrap().iter().map(|x| uuid(&x["id"])).collect::<Vec<Uuid>>();
    let all = a.get("/bookings?limit=100").await;
    let (his, hers) = (ids(&all), ids(&b.get("/bookings?limit=100").await));
    let may: Vec<Uuid> = all["bookings"].as_array().unwrap().iter().filter(|x| x["can_cancel"] == json!(true)).map(|x| uuid(&x["id"])).collect();
    let both = may.iter().find(|id| hers.contains(id)).expect("a booking that came with the copy");
    assert_eq!(a.mine("DELETE", &format!("/bookings/{both}"), Value::Null).await.status, 200);
    assert!(!ids(&a.get("/bookings?limit=100").await).contains(both));
    assert_eq!(ids(&b.get("/bookings?limit=100").await), hers);
    let own = his.iter().find(|id| !hers.contains(id)).expect("a booking made in this copy");
    assert_eq!(b.mine("DELETE", &format!("/bookings/{own}"), Value::Null).await.status, 404);
    assert!(ids(&a.get("/bookings?limit=100").await).contains(own));

    // A record that staff close is nobody's any more, and the visitor becomes somebody else.
    let me = uuid(&a.get("").await["id"]);
    sqlx::query("UPDATE people.person SET status = 'closed' WHERE id = $1").bind(me).execute(&place.pool).await.unwrap();
    assert_eq!(a.mine("GET", "", Value::Null).await.status, 401);
    a.member().await;
    assert_ne!(uuid(&a.get("").await["id"]), me);
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_changes_how_the_club_reaches_them(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo).await, Visitor::new(&demo).await);
    a.member().await;
    b.member().await;
    let (was, others) = (a.get("").await, b.get("").await);
    let id = uuid(&was["id"]);
    let home = json!({ "line1": "9 Mole Street", "line2": null, "city": "Tidewater", "region": "NY", "postal_code": "10011", "country": "US" });

    // Nothing is taken without the version that was read, and nothing of a change that is refused.
    let wanted = json!({ "phone": "+1 212 555 0177", "address": home });
    assert_eq!(a.mine("PATCH", "", wanted.clone()).await.status, 428);
    assert_eq!(a.change(&was["version"], json!({ "phone": "call me", "address": home })).await.body["field"], "phone");
    assert_eq!(a.change(&was["version"], json!({ "phone": "+1 212 555 0177", "address": { "city": "Tidewater" } })).await.body["field"], "address");
    assert_eq!(a.get("").await, was);

    let done = a.change(&was["version"], wanted).await;
    assert_eq!(done.status, 200, "{:?}", done.body);
    assert_eq!((&done.body["phone"], &done.body["address"]), (&json!("+12125550177"), &home));
    assert_eq!(a.change(&was["version"], json!({ "phone": "" })).await.status, 412);

    // The staff have it at once, and who did it.
    let seen = a.staff("GET", &format!("/v1/people/{id}"), Value::Null).await.body;
    let of = |kind: &str| seen["contacts"].as_array().unwrap().iter().find(|c| c["kind"] == kind).cloned().unwrap();
    assert_eq!(of("phone")["value"], "+12125550177");
    assert_eq!((&of("address")["line1"], &of("address")["city"]), (&json!("9 Mole Street"), &json!("Tidewater")));
    let place = a.place(&main).await;
    let by: Value =
        sqlx::query_scalar("SELECT actor FROM platform.audit_log WHERE action = 'person.updated' AND person_id = $1 ORDER BY occurred_at DESC LIMIT 1")
            .bind(id)
            .fetch_one(&place.pool)
            .await
            .unwrap();
    assert_eq!(by["kind"], "member", "{by}");

    // The name, the birth date and the email are the club's to change. They are not taken from here, and no other copy has any of it.
    let now = a.get("").await;
    a.change(&now["version"], json!({ "first_name": "Zed", "last_name": "Zed", "birth_date": "2001-01-01", "email": "zed@example.com" })).await;
    let still = a.get("").await;
    for kept in ["first_name", "last_name", "birth_date", "email", "version"] {
        assert_eq!(still[kept], now[kept], "{kept}");
    }
    assert_eq!(b.get("").await, others);
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_sees_the_club_the_way_the_staff_set_it(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let visit = a.member().await.body;
    let club = visit["club"]["id"].as_str().unwrap().to_string();
    let path = format!("/look?club_id={club}");
    let first = a.get(&path).await;
    assert_eq!(first, visit["look"], "the page starts with the look it will be told");
    assert_eq!((&first["shades"], &first["logo"]), (&Value::Null, &Value::Null), "the demo has no color of its own");

    assert_eq!(first["picture"], Value::Null, "and no picture");

    // The library holds images, and a member learns of none of them, not even by its id.
    let place = a.place(&main).await;
    let (mark, room): (Uuid, Uuid) =
        sqlx::query_as("SELECT (array_agg(id ORDER BY id))[1], (array_agg(id ORDER BY id))[2] FROM catalog.image WHERE state = 'ready'")
            .fetch_one(&place.pool)
            .await
            .unwrap();
    assert_eq!(a.mine("GET", &format!("/images/{mark}/800"), Value::Null).await.status, 404);

    // Here members have pages, so staff are shown what changes them.
    assert!(a.ask("GET", "/v1/session", None, None).await.body["has"].as_array().unwrap().contains(&json!("members")));
    // Staff choose a color, a logo and a picture, and the member has them at once.
    let ask = json!({ "club_id": club, "version": 0, "look": { "color": "#7a1420", "logo": mark, "picture": room } });
    let more = [("idempotency-key", Uuid::now_v7().to_string())];
    let saved = a.ask_with("PUT", "/v1/members/look", Some(ask), None, &more).await;
    assert_eq!(saved.status, 200, "{:?}", saved.body);
    let now = a.get(&path).await;
    assert_eq!((&now["shades"]["light"]["button"], &now["logo"], &now["picture"]), (&json!("#7a1420"), &json!(mark), &json!(room)));
    for id in [mark, room] {
        let r = a.mine("GET", &format!("/images/{id}/800"), Value::Null).await;
        assert_eq!((r.status.as_u16(), r.headers["content-type"].to_str().unwrap()), (200, "image/jpeg"));
        assert!(r.headers[header::CACHE_CONTROL].to_str().unwrap().starts_with("private"));
    }
    assert_eq!(a.mine("GET", &format!("/look?club_id={}", Uuid::now_v7()), Value::Null).await.status, 404);

    // What one visitor chose is nothing in the copy of another.
    let mut b = Visitor::new(&demo).await;
    let theirs = b.member().await.body;
    for id in [mark, room] {
        assert_eq!(b.mine("GET", &format!("/images/{id}/800"), Value::Null).await.status, 404);
    }
    assert_eq!(b.get(&format!("/look?club_id={}", theirs["club"]["id"].as_str().unwrap())).await, first);
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_sees_of_a_coach_only_what_the_coach_agreed_to(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let place = a.place(&main).await;
    // A coach with a class in the days that the member reads, and the photo that staff have of them.
    let coach: Uuid = sqlx::query_scalar(
        "SELECT i.id FROM bookings.instructor i JOIN bookings.session_staff st ON st.instructor_id = i.id AND st.removed_at IS NULL JOIN bookings.session s ON s.id = st.session_id
         JOIN bookings.activity a ON a.id = s.activity_id WHERE s.club_id = $1::uuid AND s.state = 'published' AND s.offering_id IS NULL AND s.starts_at BETWEEN now() + interval '1 day' AND now() + interval '5 days' AND a.name = 'Boxing Basics' LIMIT 1",
    )
    .bind(Uuid::parse_str(&club).unwrap())
    .fetch_one(&place.pool)
    .await
    .unwrap();
    let photo = Uuid::now_v7();
    place.files.put(&format!("photos/{photo}"), include_bytes!("../src/content/photos/studio.jpg").to_vec()).await.unwrap();
    let start = "UPDATE bookings.instructor SET photo_key = $2, member_text = 'I teach boxing.', adult = true, agreed_photo_key = $2, agreed_text = 'I teach boxing.', members_agreed_at = now(), staff_user_id = coalesce(staff_user_id, (SELECT u.id FROM platform.staff_user u WHERE NOT EXISTS (SELECT 1 FROM bookings.instructor o WHERE o.staff_user_id = u.id) LIMIT 1)) WHERE id = $1";
    let all = format!("/classes?club_id={club}");
    let shown = async |a: &mut Visitor| {
        let classes = a.get(&all).await;
        let mut of: Vec<(Value, Value)> = classes["classes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["name"] == "Boxing Basics")
            .map(|c| (c["coach_text"].clone(), c["coach_photo"].clone()))
            .collect();
        of.retain(|x| !x.0.is_null() || !x.1.is_null());
        of.first().cloned().unwrap_or_default()
    };
    let (none, whole) = ((Value::Null, Value::Null), (json!("I teach boxing."), json!(photo)));
    let sees = async |a: &mut Visitor| a.mine("GET", &format!("/coach-photos/{photo}"), Value::Null).await.status.as_u16();
    let back = async || sqlx::query(start).bind(coach).bind(format!("photos/{photo}")).execute(&place.pool).await.unwrap();
    back().await;
    assert_eq!((shown(&mut a).await, sees(&mut a).await), (whole.clone(), 200));

    // Each of these leaves the name alone, whatever the coach agreed to.
    for (what, change) in [
        ("under 18", "adult = false"),
        ("nobody said how old", "adult = NULL"),
        ("no sign-in", "staff_user_id = NULL"),
        ("no longer teaches", "state = 'left'"),
        ("no yes", "members_agreed_at = NULL, agreed_text = NULL, agreed_photo_key = NULL"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE bookings.instructor SET {change} WHERE id = $1"))).bind(coach).execute(&place.pool).await.unwrap();
        assert_eq!((shown(&mut a).await, sees(&mut a).await), (none.clone(), 404), "{what}");
        sqlx::query("UPDATE bookings.instructor SET state = 'active' WHERE id = $1").bind(coach).execute(&place.pool).await.unwrap();
        back().await;
    }
    // Words and a photo that were put under a yes are not shown, also when they came in the same second.
    sqlx::query("UPDATE bookings.instructor SET member_text = 'Something else.' WHERE id = $1").bind(coach).execute(&place.pool).await.unwrap();
    assert_eq!(shown(&mut a).await, (Value::Null, json!(photo)));
    sqlx::query("UPDATE bookings.instructor SET photo_key = 'photos/' || gen_random_uuid() WHERE id = $1").bind(coach).execute(&place.pool).await.unwrap();
    assert_eq!((shown(&mut a).await, sees(&mut a).await), (none.clone(), 404));
    back().await;

    // The club can turn it off.
    sqlx::query("UPDATE members.look SET settings = settings - 'coaches'").execute(&place.pool).await.unwrap();
    assert_eq!((shown(&mut a).await, sees(&mut a).await), (none, 404));
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_reads_what_is_theirs_and_their_childrens_alone(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    a.member().await;
    let place = a.place(&main).await;
    let me = uuid(&a.get("").await["id"]);
    let children: Vec<Uuid> = a.get("/household").await.as_array().unwrap().iter().map(|c| uuid(&c["id"])).collect();
    assert!(!children.is_empty(), "the member of the demo is a parent");
    let ours: Vec<Uuid> = children.iter().copied().chain([me]).collect();

    // Somebody else's booking, paper, bill and membership.
    let other = |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql).bind(&ours).fetch_one(&place.pool);
    let booking = other("SELECT b.id FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.person_id <> ALL($1) AND s.starts_at > now() AND b.state = 'booked' LIMIT 1").await.unwrap();
    let membership = other(
        "SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id <> ALL($1) AND m.state = 'active' LIMIT 1",
    )
    .await
    .unwrap();
    let person = other("SELECT id FROM people.person WHERE id <> ALL($1) AND status = 'active' LIMIT 1").await.unwrap();
    let bill = other(
        "SELECT i.id FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id <> ALL($1) AND i.open_minor > 0 LIMIT 1",
    )
    .await
    .unwrap();
    let at: Uuid = sqlx::query_scalar("SELECT club_id FROM billing.invoice WHERE id = $1").bind(bill).fetch_one(&place.pool).await.unwrap();
    let class = a.get("/bookings").await["bookings"][0]["class_id"].clone();
    for (method, path, body) in [
        ("DELETE", format!("/bookings/{booking}"), Value::Null),
        ("GET", format!("/bookings?person_id={person}"), Value::Null),
        ("POST", "/bookings".into(), json!({ "class_id": class, "person_id": person })),
        ("GET", format!("/memberships/{membership}/options"), Value::Null),
        ("POST", format!("/memberships/{membership}/changes/preview"), json!({ "kind": "cancel", "last_day": null })),
        ("POST", format!("/memberships/{membership}/changes"), json!({ "kind": "cancel", "last_day": null })),
        ("POST", "/sign-links".into(), json!({ "person_id": person })),
        ("GET", format!("/documents/{}/file", Uuid::now_v7()), Value::Null),
        ("GET", format!("/receipts/{bill}"), Value::Null),
        ("GET", format!("/receipts/{bill}/file"), Value::Null),
        ("GET", format!("/entry-code?person_id={person}"), Value::Null),
        ("GET", format!("/classes/fits?club_id={at}&person_id={person}"), Value::Null),
        ("POST", "/payments".into(), json!({ "club_id": at, "invoice_id": bill, "amount_minor": 100 })),
    ] {
        let reply = a.mine(method, &path, body).await;
        assert_eq!(reply.status, 404, "{method} {path}: {:?}", reply.body);
    }
    for b in a.get("/bookings?limit=100").await["bookings"].as_array().unwrap() {
        assert!(ours.contains(&uuid(&b["person_id"])));
    }
    for p in a.get("/documents").await.as_array().unwrap() {
        assert!(ours.contains(&uuid(&p["person_id"])));
    }
    let bills = a.get("/receipts?limit=100").await["receipts"].as_array().unwrap().len() as i64;
    let real: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1")
        .bind(me)
        .fetch_one(&place.pool)
        .await
        .unwrap();
    assert_eq!(bills, real.min(100));

    // What only staff may know is in no answer.
    sqlx::query("INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, '{book}', 'Shouted at Quillon', current_date - 2, '{}')")
        .bind(me)
        .execute(&place.pool)
        .await
        .unwrap();
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let has: Vec<Value> = a.get("/bookings?limit=100").await["bookings"].as_array().unwrap().iter().map(|b| b["class_id"].clone()).collect();
    let days = a.get(&format!("/classes?club_id={club}")).await;
    let open = days["classes"].as_array().unwrap().iter().find(|c| c["state"] == "open" && later(c) && !has.contains(&c["id"])).cloned().unwrap();
    let no = a.mine("POST", "/bookings", json!({ "class_id": open["id"] })).await;
    assert_eq!(no.status, 409, "{:?}", no.body);
    assert!(!no.body.to_string().contains("Quillon") && no.body["detail"].as_str().unwrap().contains("front desk"), "{:?}", no.body);
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_and_member_work_on_the_same_club(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let me = a.get("").await["id"].as_str().unwrap().to_string();
    let place = a.place(&main).await;

    // What waits for whoever comes in.
    let begun = a.get("/bookings?limit=100").await["bookings"].as_array().unwrap().clone();
    assert!(begun.iter().filter(|b| b["state"] == "booked" && b["person_id"] == json!(me)).count() >= 2, "{begun:?}");
    assert!(begun.iter().any(|b| b["state"] == "waiting"), "{begun:?}");
    // Nobody is at two places at once, and where they wait for a place counts as well.
    let at = |b: &Value, name: &str| b[name].as_str().unwrap().parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    for (n, one) in begun.iter().enumerate() {
        for other in begun[n + 1..].iter().filter(|o| o["person_id"] == one["person_id"]) {
            assert!(at(one, "ends_at") <= at(other, "starts_at") || at(other, "ends_at") <= at(one, "starts_at"), "{one:?} {other:?}");
        }
    }

    // Booked by the member, seen by the staff.
    let days = a.get(&format!("/classes?club_id={club}")).await;
    let mut booked = None;
    for c in days["classes"].as_array().unwrap().iter().filter(|c| c["state"] == "open" && later(c)) {
        let reply = a.mine("POST", "/bookings", json!({ "class_id": c["id"] })).await;
        if reply.status == 201 {
            booked = Some(reply.body);
            break;
        }
        assert_eq!(reply.status, 409, "{:?}", reply.body);
    }
    let booked = booked.expect("the member can book something this week");
    let class = booked["class_id"].as_str().unwrap().to_string();
    let roster = format!("/v1/schedule/sessions/{class}");
    let has = |page: &Value| page.to_string().contains(&me);
    let page = a.staff("GET", &roster, Value::Null).await;
    assert!(page.status == 200 && has(&page.body), "{:?}", page.body);
    let twice = a.mine("POST", "/bookings", json!({ "class_id": class })).await;
    assert_eq!((twice.status.as_u16(), twice.body["detail"].as_str()), (409, Some("This class is already booked.")));
    // The message about it would go, and does not.
    let told = a.get("/messages").await;
    assert!(told["messages"].as_array().unwrap().iter().any(|m| m["body"].as_str().unwrap_or_default().contains(booked["name"].as_str().unwrap())), "{told:?}");
    let leaves: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages.message WHERE state IN ('waiting', 'kept', 'sending')").fetch_one(&place.pool).await.unwrap();
    assert_eq!(leaves, 0);

    // Cancelled by the member, gone for the staff.
    let gone = a.mine("DELETE", &format!("/bookings/{}", booked["id"].as_str().unwrap()), Value::Null).await;
    assert_eq!((gone.status.as_u16(), gone.body["state"].as_str()), (200, Some("cancelled")), "{:?}", gone.body);
    let state: String = sqlx::query_scalar("SELECT state FROM bookings.booking WHERE id = $1").bind(uuid(&booked["id"])).fetch_one(&place.pool).await.unwrap();
    assert_eq!(state, "cancelled");

    // Booked by the staff, seen by the member.
    let by_staff = a.staff("POST", "/v1/bookings", json!({ "session_id": class, "person_id": me })).await;
    assert_eq!(by_staff.status, 201, "{:?}", by_staff.body);
    assert!(a.get("/bookings?limit=100").await["bookings"].as_array().unwrap().iter().any(|b| b["class_id"] == json!(class)));

    // The last place goes, so the member waits, and gets the place that comes free.
    a.mine("DELETE", &format!("/bookings/{}", by_staff.body["id"].as_str().unwrap()), Value::Null).await;
    let (full,): (i32,) = sqlx::query_as("UPDATE bookings.session SET capacity = greatest(taken, 1), waitlist_size = 5 WHERE id = $1 RETURNING taken")
        .bind(uuid(&json!(class)))
        .fetch_one(&place.pool)
        .await
        .unwrap();
    if full > 0 {
        let no = a.mine("POST", "/bookings", json!({ "class_id": class })).await;
        assert_eq!(no.status, 409, "{:?}", no.body);
        let waits = a.mine("POST", "/bookings", json!({ "class_id": class, "or_wait": true })).await;
        assert_eq!((waits.status.as_u16(), waits.body["state"].as_str()), (201, Some("waiting")), "{:?}", waits.body);
        assert!(waits.body["in_line"].as_i64().unwrap() >= 1);
    }

    // What a place can cost is there before it is booked.
    let days = a.get(&format!("/classes?club_id={club}")).await;
    let costs = days["classes"].as_array().unwrap();
    assert!(costs.iter().any(|c| c["late_cost"].is_string()), "{days:?}");
    assert!(costs.iter().all(|c| c["late_cost"].is_string() == c["free_until"].is_string()), "{days:?}");

    // Moved by the club, the member reads the start they booked. Cancelled by the club, it stays until its day is over.
    a.mine("POST", "/bookings", json!({ "class_id": class, "or_wait": true })).await;
    let mine = async |a: &mut Visitor| {
        let all = a.get("/bookings?limit=100").await["bookings"].as_array().unwrap().clone();
        all.into_iter().find(|b| b["class_id"] == json!(class) && b["person_id"] == json!(me)).unwrap()
    };
    let read = mine(&mut a).await;
    assert_eq!((&read["moved_from"], &read["cancelled_by_club"]), (&Value::Null, &json!(false)));
    sqlx::query("UPDATE bookings.booking SET moved_from = now() WHERE id = $1").bind(uuid(&read["id"])).execute(&place.pool).await.unwrap();
    assert!(mine(&mut a).await["moved_from"].is_string());
    let off = a.staff("POST", &format!("{roster}/cancel"), json!({ "reason": "The coach owes the club money" })).await;
    assert_eq!(off.status, 200, "{:?}", off.body);
    let read = mine(&mut a).await;
    assert_eq!((&read["state"], &read["cancelled_by_club"], &read["can_cancel"]), (&json!("cancelled"), &json!(true), &json!(false)));
    assert!(read["moved_from"].is_null() && !read.to_string().contains("owes"), "why it was cancelled is for staff: {read:?}");

    // Whoever the visitor is has a photo, so the desk asks for none.
    let photo: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM people.person_photo WHERE person_id = $1)")
        .bind(uuid(&json!(me)))
        .fetch_one(&place.pool)
        .await
        .unwrap();
    assert!(photo);

    // The code at the door is the member's own.
    let code = a.mine("GET", "/entry-code", Value::Null).await;
    assert_eq!(code.headers[header::CACHE_CONTROL], "no-store");
    assert!(code.body["picture"].as_str().unwrap().contains("<svg") && !code.body["code"].as_str().unwrap().is_empty());
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_parent_shows_the_code_of_a_child_and_of_nobody_else(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    a.member().await;
    let place = a.place(&main).await;
    let me = a.get("").await["id"].clone();
    let household = a.get("/household").await;
    let may = |c: &Value| c["rights"].as_array().unwrap().contains(&json!("book_for"));
    let child = household.as_array().unwrap().iter().find(|c| may(c)).expect("a child of the member")["id"].clone();
    let of = |who: &Value| format!("/entry-code?person_id={}", who.as_str().unwrap());

    let own = a.get("/entry-code").await;
    assert_eq!((&own["person_id"], &own["people"][0]), (&me, &me));
    assert!(own["people"].as_array().unwrap().contains(&child), "{own:?}");
    let first = a.mine("GET", &of(&child), Value::Null).await;
    assert_eq!((first.status.as_u16(), &first.body["person_id"]), (200, &child));
    assert_eq!(first.headers[header::CACHE_CONTROL], "no-store");
    // The desk reads the child from it, and not the parent.
    let (desk, club): (Uuid, Uuid) =
        sqlx::query_as("SELECT x.id, x.club_id FROM access.point x JOIN people.person p ON p.home_club_id = x.club_id WHERE p.id = $1 AND x.kind = 'desk' AND x.closed_at IS NULL LIMIT 1")
            .bind(uuid(&child))
            .fetch_one(&place.pool)
            .await
            .unwrap();
    let scan = a.staff("POST", "/v1/desk/scan", json!({ "club_id": club, "point_id": desk, "text": first.body["code"] })).await;
    assert_eq!((scan.status.as_u16(), &scan.body["card"]["person_id"]), (200, &child), "{:?}", scan.body);

    // Activity names the parent, and once for as long as the page is open.
    assert_eq!(a.mine("GET", &of(&child), Value::Null).await.status, 200);
    let shown: Vec<(Value, Uuid)> =
        sqlx::query_as("SELECT actor, person_id FROM platform.audit_log WHERE action = 'entry_code.shown'").fetch_all(&place.pool).await.unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!((&shown[0].0["id"], &shown[0].0["kind"], json!(shown[0].1)), (&me, &json!("member"), child.clone()));

    // Somebody who is not there, another adult, and a child without the right all read the same.
    let adult: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE id <> $1 AND status = 'active' AND birth_date < current_date - 7300 LIMIT 1")
        .bind(uuid(&me))
        .fetch_one(&place.pool)
        .await
        .unwrap();
    let none = a.mine("GET", &of(&json!(Uuid::now_v7())), Value::Null).await;
    assert_eq!(none.status, 404);
    assert_eq!(a.mine("GET", &of(&json!(adult)), Value::Null).await.body, none.body);
    sqlx::query("UPDATE people.relationship SET rights = array_remove(rights, 'book_for') WHERE from_person_id = $1")
        .bind(uuid(&me))
        .execute(&place.pool)
        .await
        .unwrap();
    assert_eq!(a.mine("GET", &of(&child), Value::Null).await.body, none.body);
    assert_eq!(a.get("/entry-code").await["people"], json!([me]));
    end(&main).await;
}

/// For every class of two weeks and everybody the member may book for: what the list of fitting classes says, and what the page of the
/// class and the desk say. A full class and one that cannot be booked yet still fit.
async fn same_as_the_class(a: &mut Visitor, club: &str) -> (usize, usize) {
    const DECIDE: [&str; 6] = ["age", "no_birth_date", "plan_closed", "not_covered", "members_only", "staff_only"];
    let start = a.get(&format!("/classes?club_id={club}")).await["from"].as_str().unwrap().parse::<chrono::NaiveDate>().unwrap();
    let span = format!("club_id={club}&from={start}&to={}", start + chrono::Days::new(13));
    let classes = a.get(&format!("/classes?{span}")).await;
    let people: Vec<Value> = a.get("/entry-code").await["people"].as_array().unwrap().clone();
    let mut fits = Vec::new();
    for p in &people {
        let found = a.get(&format!("/classes/fits?{span}&person_id={}", p.as_str().unwrap())).await;
        fits.push(found["class_ids"].as_array().unwrap().clone());
    }
    let (mut yes, mut no) = (0, 0);
    for c in classes["classes"].as_array().unwrap() {
        let id = c["id"].as_str().unwrap();
        let cover = a.get(&format!("/classes/{id}/cover")).await;
        assert_eq!(cover.as_array().unwrap().len(), people.len());
        for (person, fits) in people.iter().zip(&fits) {
            let fits = fits.contains(&c["id"]);
            let said = cover.as_array().unwrap().iter().find(|x| x["person_id"] == *person).unwrap();
            let stands = if said["covered"] == true {
                true
            } else {
                let check = a.staff("GET", &format!("/v1/bookings/check?session_id={id}&person_id={}", person.as_str().unwrap()), Value::Null).await;
                !check.body["refusals"].as_array().unwrap().iter().any(|r| DECIDE.contains(&r["code"].as_str().unwrap()))
            };
            assert_eq!(fits, stands, "{} on {}: {said:?}", c["name"], c["date"]);
            // What cancelling late costs is said for this person, by what they pay with.
            let pack = said["by"].as_str().is_some_and(|b| b.ends_with(" left"));
            let costs =
                c["late_cost"].as_str().filter(|_| said["covered"] == true).and_then(|all| match all.strip_suffix("the session if you book with a pack.") {
                    Some(act) => pack.then(|| format!("{act}a visit.")),
                    None => Some(all.to_string()),
                });
            assert_eq!(said["late_cost"], json!(costs), "{} on {}: {said:?}", c["name"], c["date"]);
            if fits { yes += 1 } else { no += 1 }
        }
    }
    (yes, no)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_fits_says_the_same_as_the_class(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let place = a.place(&main).await;
    let (yes, no) = same_as_the_class(&mut a, &club).await;
    assert!(yes > 0 && no > 0, "{yes} fit and {no} do not");

    // A plan for some hours only, a freeze in the middle, a pack, and classes that ask for more.
    let run = async |sql: &'static str| sqlx::query(sql).bind(uuid(&json!(club))).execute(&place.pool).await.unwrap();
    run("INSERT INTO access.plan_access (id, plan_id, every_club, opens, closes) SELECT gen_random_uuid(), id, false, 540, 1020 FROM catalog.plan WHERE $1::uuid IS NOT NULL").await;
    run("UPDATE bookings.booking_rule SET who = 'members' WHERE $1::uuid IS NOT NULL AND is_default").await;
    same_as_the_class(&mut a, &club).await;
    run("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) SELECT gen_random_uuid(), m.id, platform.today($1) + 4, platform.today($1) + 8 FROM memberships.membership m
         JOIN billing.account a ON a.id = m.account_id WHERE platform.runner(m.club_id, 'memberships', a.person_id) IS DISTINCT FROM 'there' AND m.club_id = $1
           AND m.state = 'active' AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND coalesce(f.ends_on, 'infinity') >= platform.today($1))")
    .await;
    let me = uuid(&a.get("").await["id"]);
    sqlx::query("INSERT INTO bookings.pack (id, person_id, name, entitlement, sessions, used, expires_on) SELECT gen_random_uuid(), $1, 'Ten classes', code, 10, 3, current_date + 6 FROM bookings.entitlement")
        .bind(me)
        .execute(&place.pool)
        .await
        .unwrap();
    same_as_the_class(&mut a, &club).await;

    // One question is for two weeks at most.
    let today: chrono::NaiveDate = a.get(&format!("/classes?club_id={club}")).await["from"].as_str().unwrap().parse().unwrap();
    let long = a.mine("GET", &format!("/classes/fits?club_id={club}&from={today}&to={}", today + chrono::Days::new(14)), Value::Null).await;
    assert_eq!((long.status.as_u16(), long.body["field"].as_str()), (422, Some("to")));
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_reads_what_a_freeze_an_end_and_a_paper_mean(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    a.member().await;
    let place = a.place(&main).await;
    let plan = a.get("/memberships").await.as_array().unwrap().iter().find(|m| m["pays"] == json!(true) && m["state"] == "active").cloned().unwrap();
    let id = plan["id"].as_str().unwrap().to_string();
    let (options, preview) = (a.get(&format!("/memberships/{id}/options")).await, format!("/memberships/{id}/changes/preview"));
    let says = |r: &Reply| r.body["says"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect::<Vec<_>>();

    // Everybody on it, and the classes of the member and the children that fall into the freeze.
    let first: chrono::NaiveDate = options["freeze"]["first_day"].as_str().unwrap().parse().unwrap();
    let until = first + chrono::Days::new(29);
    let freeze = a.mine("POST", &preview, json!({ "kind": "freeze", "from": first, "until": until })).await;
    let told = says(&freeze);
    let covers: Vec<&str> = plan["covers"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    if covers.len() > 1 {
        let all = told.iter().find(|s| s.starts_with("This is for everyone on the membership")).unwrap_or_else(|| panic!("{told:?}"));
        assert!(covers.iter().all(|c| all.contains(c)), "{all}");
    }
    let ours: Vec<Uuid> = a.get("/entry-code").await["people"].as_array().unwrap().iter().map(uuid).collect();
    let booked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.person_id = ANY($1) AND b.state = 'booked' AND b.covered_by = 'membership'
           AND s.state = 'published' AND s.on_date BETWEEN $2 AND $3 AND b.person_id IN (SELECT person_id FROM memberships.membership_person WHERE membership_id = $4)",
    )
    .bind(&ours)
    .bind(first)
    .bind(until)
    .bind(uuid(&plan["id"]))
    .fetch_one(&place.pool)
    .await
    .unwrap();
    let of_ours = |s: &&String| (s.contains("stays booked") || s.contains("They stay booked")) && !s.starts_with("A class that");
    assert_eq!(told.iter().any(|s| of_ours(&s)), booked > 0, "{booked} booked: {told:?}");

    // The last payment is the last bill there will be, and never before the next one.
    let last: chrono::NaiveDate = options["cancel"]["first_last_day"].as_str().unwrap().parse().unwrap();
    for day in [last, last + chrono::Days::new(70)] {
        let left = a.mine("POST", &preview, json!({ "kind": "cancel", "last_day": day })).await;
        let told = says(&left);
        assert_eq!(left.status, 200, "{:?}", left.body);
        assert_eq!(told[0], format!("Your last day is {day}."));
        let payments: Vec<&String> = told.iter().filter(|s| s.contains("payment is")).collect();
        let on = |s: &str| s.trim_end_matches('.').rsplit(' ').next().unwrap().parse::<chrono::NaiveDate>().unwrap();
        match payments.as_slice() {
            [] => assert!(told.contains(&"There is nothing more to pay.".to_string()), "{told:?}"),
            [only] => assert!(only.starts_with("Your last payment is") && on(only) <= day, "{told:?}"),
            [next, end] => {
                assert!(next.starts_with("Your next payment is") && end.starts_with("Your last payment is"), "{told:?}");
                assert!(on(next) < on(end) && on(end) <= day, "{told:?}");
            }
            _ => panic!("{told:?}"),
        }
    }

    // A bill says when it is due, and when it was paid.
    for r in a.get("/receipts?limit=100").await["receipts"].as_array().unwrap() {
        let bill = a.get(&format!("/receipts/{}", r["id"].as_str().unwrap())).await;
        assert_eq!(r["due_on"], bill["due_on"]);
        assert_eq!(
            r["paid_on"].is_null(),
            r["state"] == "open" || bill["put"].as_array().unwrap().iter().all(|p| p["amount_minor"].as_i64().unwrap() <= 0 || p["kind"] == "taken_off"),
            "{r:?}"
        );
    }

    // A paper that only a class asks for names the next one of it, and is signed like any other.
    let waits = a.get("/documents").await[0].clone();
    assert!(waits["before"].is_null(), "{waits:?}");
    let person = waits["person_id"].clone();
    let has = a.get("/bookings?limit=100").await.to_string();
    let classes = a.get(&format!("/classes?club_id={}", plan["club_id"].as_str().unwrap())).await;
    let free = |c: &&Value| c["state"] == "open" && later(c) && !has.contains(c["id"].as_str().unwrap());
    let class = classes["classes"].as_array().unwrap().iter().find(free).cloned().unwrap();
    sqlx::query("INSERT INTO bookings.booking (id, session_id, person_id, state, covered_by) VALUES (gen_random_uuid(), $1, $2, 'booked', 'open')")
        .bind(uuid(&class["id"]))
        .bind(uuid(&person))
        .execute(&place.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE documents.requirement SET asked = 'booking', activity = (SELECT upper(a.name) FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id WHERE s.id = $1)")
        .bind(uuid(&class["id"]))
        .execute(&place.pool)
        .await
        .unwrap();
    let papers = a.get("/documents").await;
    let theirs: Vec<&Value> = papers.as_array().unwrap().iter().filter(|p| p["person_id"] == person).collect();
    assert!(!theirs.is_empty() && papers.as_array().unwrap().iter().all(|p| p["at_door"] == false && p["before"].is_object()), "{papers:?}");
    let at = |v: &Value| v["starts_at"].as_str().unwrap().parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    assert!(theirs.iter().all(|p| at(&p["before"]) <= at(&class)), "{theirs:?}");
    assert_eq!(a.mine("POST", "/sign-links", json!({ "person_id": person })).await.status, 201);
    end(&main).await;
}

/// The paper of a bill and its page are compared fact by fact, in the words and the order they are drawn.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_paper_of_a_bill_says_what_its_page_says(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    a.member().await;
    let place = a.place(&main).await;
    let me = uuid(&a.get("").await["id"]);
    sqlx::query("UPDATE people.person SET first_name = 'Żółcisława', last_name = 'Παπαδοπούλου-Núñez' WHERE id = $1")
        .bind(me)
        .execute(&place.pool)
        .await
        .unwrap();
    let (account, club): (Uuid, Uuid) = sqlx::query_as("SELECT id, club_id FROM billing.account WHERE person_id = $1 ORDER BY created_at, id LIMIT 1")
        .bind(me)
        .fetch_one(&place.pool)
        .await
        .unwrap();
    let (sender, number): (String, String) =
        sqlx::query_as("SELECT legal_name, tax_number FROM billing.club_settings WHERE club_id = $1").bind(club).fetch_one(&place.pool).await.unwrap();
    let usd = |v: &Value| {
        let n = v.as_i64().unwrap();
        format!("{}${}.{:02}", if n < 0 { "-" } else { "" }, n.abs() / 100, n.abs() % 100)
    };
    let day = |d: chrono::NaiveDate| d.format("%B %-d, %Y").to_string();

    // What was put against each, and what its paper is called then.
    for (title, heading, open, put) in [
        ("Invoice", "", true, &[][..]),
        ("Receipt", "Paid", false, &[("payment", 60), ("payment", 40)]),
        ("Receipt", "Paid", false, &[("credit", 30), ("payment", 70)]),
        ("Invoice", "Paid", true, &[("payment", 25)]),
        ("Receipt", "Paid and taken off", false, &[("payment", 50), ("write_off", 50)]),
        ("Invoice", "Taken off", false, &[("write_off", 100)]),
    ] {
        let lines = json!([{ "description": "Swim camp", "amount_minor": 4_300 }, { "description": "Towel", "amount_minor": 1_100, "tax_category": "none" }]);
        let bill = a.staff("POST", "/v1/invoices", json!({ "account_id": account, "lines": lines })).await;
        assert_eq!(bill.status, 201, "{:?}", bill.body);
        let (id, total) = (uuid(&bill.body["id"]), bill.body["total_minor"].as_i64().unwrap());
        for (n, (kind, percent)) in put.iter().enumerate() {
            // Late in the evening by the clock of the club, which is another day in London.
            sqlx::query("INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id, created_at) VALUES ($1, $2, $3, $4, $2, '2027-01-02T03:30:00Z'::timestamptz + make_interval(mins => $5))")
                .bind(Uuid::now_v7())
                .bind(id)
                .bind(if *percent == 50 && n == 1 { total - total / 2 } else if *percent == 70 { total - total * 30 / 100 } else if *percent == 40 { total - total * 60 / 100 } else { total * percent / 100 })
                .bind(kind)
                .bind(n as i32)
                .execute(&place.pool)
                .await
                .unwrap();
        }
        let page = a.get(&format!("/receipts/{id}")).await;
        assert_eq!((page["open_minor"].as_i64().unwrap() > 0, page["tax_minor"].as_i64().unwrap() > 0), (open, true), "{put:?} {page:?}");

        let file = a.mine("GET", &format!("/receipts/{id}/file"), Value::Null).await;
        let is = |name: &str| file.headers[name].to_str().unwrap().to_string();
        assert_eq!(
            (file.status.as_u16(), is("content-type"), is("cache-control"), is("x-content-type-options")),
            (200, "application/pdf".into(), "no-store".into(), "nosniff".into())
        );
        assert_eq!(is("content-disposition"), format!("attachment; filename=\"{title}-{}.pdf\"", page["number"].as_str().unwrap()));
        assert!(file.bytes.len() < 200_000, "{}", file.bytes.len());
        let text = common::pdf::text(&file.bytes);
        let says = |what: &str| assert!(text.contains(what), "{what:?} is not in {text}");
        assert!(text.starts_with(&format!("{title}\n{}\nFrom\n{sender}\n", page["number"].as_str().unwrap())), "{text}");
        says(&format!("Tax number {number}\n"));
        says("\nTo\nŻółcisława Παπαδοπούλου-Núñez\n");

        // Every sum of the page with the words before it, and no other.
        let mut sums = vec![("Total".to_string(), usd(&page["total_minor"]))];
        sums.extend(page["lines"].as_array().unwrap().iter().map(|l| (l["what"].as_str().unwrap().to_string(), usd(&l["amount_minor"]))));
        for t in page["taxes"].as_array().unwrap() {
            let rate = format!("{}%", t["rate_ppm"].as_i64().unwrap() as f64 / 10_000.0);
            sums.push((format!("Includes {}, {rate} of {}", t["name"].as_str().unwrap(), usd(&t["base_minor"])), usd(&t["tax_minor"])));
        }
        for p in page["put"].as_array().unwrap() {
            let what = match p["kind"].as_str().unwrap() {
                "payment" => "Payment",
                "credit" => "Your credit",
                "write_off" => "Taken off by the club",
                other => panic!("{other}"),
            };
            sums.push((what.into(), usd(&p["amount_minor"])));
            says(&format!("{what}\n{}\nJanuary 1, 2027\n", usd(&p["amount_minor"])));
        }
        if open {
            sums.push(("Still to pay".into(), usd(&page["open_minor"])));
            says("Due\n");
            says(&day(page["due_on"].as_str().unwrap().parse().unwrap()));
        }
        for (what, sum) in &sums {
            says(&format!("{what}\n{sum}\n"));
        }
        let drawn = text.lines().filter(|l| l.trim_start_matches('-').starts_with('$')).count();
        assert_eq!(drawn, sums.len(), "{text}");
        says(&day(page["date"].as_str().unwrap().parse().unwrap()));
        assert_eq!(
            ["Paid", "Paid and taken off", "Taken off"].into_iter().filter(|h| text.contains(&format!("\n{h}\n"))).collect::<Vec<_>>(),
            if heading.is_empty() { vec![] } else { vec![heading] },
            "{text}"
        );
    }

    // The name and the number of the club on a bill are the ones it was sent with.
    let sent: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1 AND kind = 'invoice' ORDER BY created_at DESC, id DESC LIMIT 1")
        .bind(account)
        .fetch_one(&place.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE billing.club_settings SET legal_name = 'Another Name Ltd', tax_number = '99-9999999' WHERE club_id = $1")
        .bind(club)
        .execute(&place.pool)
        .await
        .unwrap();
    let text = common::pdf::text(&a.mine("GET", &format!("/receipts/{sent}/file"), Value::Null).await.bytes);
    assert!(text.contains(&sender) && text.contains(&number) && !text.contains("Another Name") && !text.contains("99-9999999"), "{text}");
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_pays_freezes_leaves_and_signs(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    a.member().await;
    let place = a.place(&main).await;

    // Another sum than the one that was shown takes nothing, and what is paid is paid once.
    let owes = a.get("/balance").await.as_array().unwrap().iter().find(|b| b["owes_minor"].as_i64().unwrap() > 0).cloned().expect("a bill waits");
    let club = owes["club_id"].clone();
    let sum = owes["owes_minor"].as_i64().unwrap();
    let pay = |minor: i64, card: Value| json!({ "club_id": club, "amount_minor": minor, "card": card });
    assert_eq!(a.mine("POST", "/payments", pay(sum - 1, Value::Null)).await.status, 409);
    let count = || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.payment WHERE state <> 'declined'").fetch_one(&place.pool);
    let before = count().await.unwrap();
    // Two pages of the same visitor press at the same moment.
    let mut twin = Visitor { demo: demo.clone(), cookies: a.cookies.clone(), token: a.token.clone() };
    let (one, two) = tokio::join!(a.mine("POST", "/payments", pay(sum, json!("mastercard"))), twin.mine("POST", "/payments", pay(sum, json!("mastercard"))));
    let (paid, not) = if one.status == 200 { (one, two) } else { (two, one) };
    assert_eq!((paid.status.as_u16(), paid.body["state"].as_str()), (200, Some("paid")), "{:?}", paid.body);
    assert_eq!(not.status, 409, "{:?}", not.body);
    assert_eq!(count().await.unwrap(), before + 1);
    // Staff see who asked for it, and of no other payment that a member did.
    let own: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment WHERE actor ->> 'kind' = 'member'").fetch_one(&place.pool).await.unwrap();
    let shown = a.staff("GET", &format!("/v1/payments/{own}"), Value::Null).await;
    assert_eq!((shown.status.as_u16(), shown.body["cause"].as_str()), (200, Some("member")), "{:?}", shown.body);
    let listed = a.staff("GET", "/v1/payments/page?sort=-on", Value::Null).await;
    assert_eq!(listed.status, 200, "{:?}", listed.body);
    let asked: Vec<_> = listed.body["rows"].as_array().unwrap().iter().filter(|p| p["cause"] == "member").map(|p| p["id"].clone()).collect();
    assert_eq!(asked, [json!(own)]);
    assert_eq!(a.mine("POST", "/payments", pay(sum, Value::Null)).await.status, 409);
    let now = a.get("/balance").await.as_array().unwrap().iter().find(|b| b["club_id"] == club).cloned().unwrap();
    assert_eq!((now["owes_minor"].as_i64(), now["pays_with"].as_str()), (Some(0), Some("Mastercard ending 4444")));
    assert_eq!(a.mine("POST", "/card", json!({ "club_id": club, "card": "visa" })).await.body["pays_with"], "Visa ending 4242");
    assert_eq!(a.mine("POST", "/card", json!({ "club_id": club, "card": "mastercard" })).await.status, 200);
    let usual: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.payment_method w JOIN billing.account a ON a.id = w.account_id WHERE a.person_id = $1 AND a.club_id = $2 AND w.is_default")
        .bind(uuid(&a.get("").await["id"]))
        .bind(uuid(&club))
        .fetch_one(&place.pool)
        .await
        .unwrap();
    assert_eq!(usual, 1);

    // Of two bills one is paid, and the other stays open.
    let account: Uuid = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2 ORDER BY created_at, id LIMIT 1")
        .bind(uuid(&a.get("").await["id"]))
        .bind(uuid(&club))
        .fetch_one(&place.pool)
        .await
        .unwrap();
    let mut made = Vec::new();
    for (what, minor) in [("Towel", 1_100), ("Swim camp", 4_300)] {
        let bill = a.staff("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": what, "amount_minor": minor }] })).await;
        assert_eq!(bill.status, 201, "{:?}", bill.body);
        made.push((bill.body["id"].clone(), bill.body["open_minor"].as_i64().unwrap()));
    }
    let ((towel, small), (camp, large)) = (made[0].clone(), made[1].clone());
    let one = |bill: &Value, minor: i64| json!({ "club_id": club, "invoice_id": bill, "amount_minor": minor });
    let shown = a.get(&format!("/receipts/{}", camp.as_str().unwrap())).await;
    assert_eq!((shown["open_minor"].as_i64(), shown["lines"][0]["what"].as_str(), shown["put"].as_array().unwrap().len()), (Some(large), Some("Swim camp"), 0));
    let taxes: i64 = shown["taxes"].as_array().unwrap().iter().map(|t| t["tax_minor"].as_i64().unwrap()).sum();
    assert_eq!(Some(taxes), shown["tax_minor"].as_i64(), "each rate of the bill: {shown:?}");
    assert_eq!(a.mine("POST", "/payments", one(&camp, small + large)).await.status, 409, "the whole balance is another sum than this bill");
    let paid = a.mine("POST", "/payments", one(&camp, large)).await;
    assert_eq!((paid.status.as_u16(), paid.body["state"].as_str()), (200, Some("paid")), "{:?}", paid.body);
    assert_eq!(a.mine("POST", "/payments", one(&camp, large)).await.status, 409);
    let receipt = a.get(&format!("/receipts/{}", camp.as_str().unwrap())).await;
    assert_eq!(
        (receipt["open_minor"].as_i64(), receipt["put"][0]["kind"].as_str(), receipt["put"][0]["label"].as_str()),
        (Some(0), Some("payment"), Some("Mastercard ending 4444"))
    );
    assert_eq!(receipt["put"][0]["amount_minor"].as_i64(), Some(large));
    assert_eq!(a.get(&format!("/receipts/{}", towel.as_str().unwrap())).await["open_minor"].as_i64(), Some(small));

    // A freeze is shown first and saved as it was shown. Longer than the terms allow is refused.
    let plan = a.get("/memberships").await.as_array().unwrap().iter().find(|m| m["pays"] == json!(true) && m["state"] == "active").cloned().unwrap();
    let id = plan["id"].as_str().unwrap().to_string();
    // The member is offered what the club's rules say, as staff read them. Those are asked first, in case it turns midnight.
    let ways = a.staff("GET", &format!("/v1/memberships/{id}/freezes"), Value::Null).await;
    let mut options = a.get(&format!("/memberships/{id}/options")).await;
    let rule = ways.body.as_array().unwrap().iter().find(|w| w["code"] == "ordinary").unwrap();
    let offer = &options["freeze"];
    assert!(offer["first_day"].as_str() > rule["first_day"].as_str(), "never from today on: {offer:?}");
    assert_eq!(offer["fee"]["amount_minor"].as_i64().unwrap_or(0), rule["fee_minor"].as_i64().unwrap());
    assert_eq!((&offer["fee_once"], offer["least_days"].as_i64()), (&rule["fee_once"], Some(rule["min_days"].as_i64().unwrap_or(1))));
    if let Some(left) = rule["days_left"].as_i64() {
        assert!(offer["most_days"].as_i64().unwrap() <= left, "{offer:?} {rule:?}");
    }
    // Nobody else pays a part of it, so the price on the page is what this member pays.
    let shared: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM billing.split WHERE membership_id = $1) + (SELECT count(*) FROM memberships.membership_share WHERE membership_id = $1)",
    )
    .bind(uuid(&plan["id"]))
    .fetch_one(&place.pool)
    .await
    .unwrap();
    assert_eq!(shared, 0);
    let (preview, change) = (format!("/memberships/{id}/changes/preview"), format!("/memberships/{id}/changes"));
    // At midnight the first day is over. Refused for that alone, it is read again, once.
    let over = |r: &Reply| r.status == 422 && r.body["detail"] == "Choose a day after today.";
    for again in [true, false] {
        let first: chrono::NaiveDate = options["freeze"]["first_day"].as_str().unwrap().parse().unwrap();
        let freeze = |days: u64| json!({ "kind": "freeze", "from": first, "until": first + chrono::Days::new(days - 1) });
        let long = a.mine("POST", &preview, freeze(options["freeze"]["most_days"].as_u64().unwrap() + 1)).await;
        let shown = a.mine("POST", &preview, freeze(30)).await;
        let still = a.get(&format!("/memberships/{id}/options")).await;
        if again && still["freeze"]["first_day"] != options["freeze"]["first_day"] {
            options = still;
            continue;
        }
        assert_eq!((long.status.as_u16(), shown.status.as_u16()), (409, 200), "{:?} {:?}", long.body, shown.body);
        assert_eq!(still, options, "looking changes nothing");
        let saved = a.mine("POST", &change, freeze(30)).await;
        if again && over(&saved) {
            options = a.get(&format!("/memberships/{id}/options")).await;
            continue;
        }
        assert_eq!((saved.status.as_u16(), &saved.body), (201, &shown.body));
        break;
    }
    let after = a.get(&format!("/memberships/{id}/options")).await;
    assert!(after["freeze"].is_null() && !after["note"].is_null(), "{after:?}");
    assert_eq!(a.staff("GET", &format!("/v1/memberships/{id}"), Value::Null).await.status, 200);

    // Leaving too soon is refused, and the first day the terms allow is not.
    let last: chrono::NaiveDate = after["cancel"]["first_last_day"].as_str().unwrap().parse().unwrap();
    let leave = |day: chrono::NaiveDate| json!({ "kind": "cancel", "last_day": day });
    if after["cancel"]["notice_days"].as_i64().unwrap() > 0 {
        assert_eq!(a.mine("POST", &format!("/memberships/{id}/changes"), leave(last - chrono::Days::new(1))).await.status, 409);
    }
    let left = a.mine("POST", &format!("/memberships/{id}/changes"), leave(last)).await;
    assert_eq!(left.status, 201, "{:?}", left.body);
    assert_eq!(a.get("/memberships").await.as_array().unwrap().iter().find(|m| m["id"] == json!(id)).unwrap()["ends_on"], json!(last));

    // A paper is signed inside the member's own pages, and the signed one can be read.
    let papers = a.get("/documents").await.as_array().unwrap().clone();
    assert!(!papers.is_empty(), "a paper waits");
    let person = papers[0]["person_id"].clone();
    let link = a.mine("POST", "/sign-links", json!({ "person_id": person })).await;
    let url = link.body["url"].as_str().unwrap();
    let code = url.strip_prefix("/my/sign#").expect("it leads nowhere else").to_string();
    assert_eq!(a.staff("GET", "/v1/sign", Value::Null).await.status, 401);
    let page = Client::new(&place).with("x-harbor-request", "1").with("x-harbor-link", &code).get("/v1/sign").await;
    assert_eq!(page.status, 200, "{:?}", page.body);
    assert_eq!(page.body["asks_code"], json!(false));
    assert_eq!(
        page.body["papers"].as_array().unwrap().iter().filter(|p| p["person_id"] == person).count(),
        papers.iter().filter(|p| p["person_id"] == person).count()
    );
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_paid_while_the_club_decides_about_an_ended_place(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let club = a.member().await.body["club"]["id"].clone();
    let me = uuid(&a.get("").await["id"]);
    let place = a.place(&main).await;
    let program: Uuid = sqlx::query_scalar(
        "SELECT o.id FROM bookings.offering o JOIN bookings.season n ON n.id = o.season_id WHERE n.club_id = $1 AND n.state = 'published' AND o.state = 'published' AND o.team_size IS NULL
           AND n.starts_on > platform.today($1) AND o.taken < o.capacity AND NOT EXISTS (SELECT 1 FROM bookings.offering_part p WHERE p.offering_id = o.id) ORDER BY o.id LIMIT 1",
    )
    .bind(uuid(&club))
    .fetch_one(&place.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO billing.price (id, offering_id, amount_minor, actor) VALUES (gen_random_uuid(), $1, 18000, '{}')")
        .bind(program)
        .execute(&place.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE bookings.offering SET money = 'here' WHERE id = $1").bind(program).execute(&place.pool).await.unwrap();
    let quote = a.staff("GET", &format!("/v1/programs/{program}/quote?person_id={me}&payer_id={me}"), Value::Null).await;
    assert_eq!(quote.status, 200, "{:?}", quote.body);
    let sale = json!({ "person_id": me, "payer_id": me, "seen": quote.body["seen"], "agreed": true, "reason": "Asked at the desk" });
    let made = a.staff("POST", &format!("/v1/programs/{program}/enrolments"), sale).await;
    assert_eq!(made.status, 201, "{:?}", made.body);
    let ended = a.staff("POST", &format!("/v1/enrolments/{}/cancel", made.body["id"].as_str().unwrap()), json!({ "reason": "Moves away" })).await;
    assert_eq!(ended.status, 200, "{:?}", ended.body);

    // Neither money nor credit moves, and the card that was picked is not kept.
    let owes = a.get("/balance").await.as_array().unwrap().iter().find(|b| b["club_id"] == club).unwrap()["owes_minor"].as_i64().unwrap();
    assert!(owes > 0);
    let left = || {
        sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT (SELECT count(*) FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = $1),
               (SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1),
               (SELECT count(*) FROM billing.settlement s JOIN billing.invoice i ON i.id = s.invoice_id JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1)",
        )
        .bind(me)
        .fetch_one(&place.pool)
    };
    let before = left().await.unwrap();
    let bill = uuid(&made.body["place"]["invoice_id"]);
    let open: i64 = sqlx::query_scalar("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(bill).fetch_one(&place.pool).await.unwrap();
    let one = |bill: Uuid, minor: i64| json!({ "club_id": club, "invoice_id": bill, "amount_minor": minor, "card": "mastercard" });
    for body in [one(bill, open), json!({ "club_id": club, "amount_minor": owes, "card": "mastercard" })] {
        let no = a.mine("POST", "/payments", body).await;
        assert_eq!(
            (no.status.as_u16(), no.body["detail"].as_str()),
            (409, Some("The club is still working out what you owe for this. Nothing was taken.")),
            "{:?}",
            no.body
        );
        assert_eq!(left().await.unwrap(), before);
    }

    // Another bill is paid by itself meanwhile, and nothing of it goes to the one that waits.
    let (other, minor): (Uuid, i64) = sqlx::query_as(
        "SELECT i.id, i.open_minor FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1 AND i.club_id = $2 AND i.open_minor > 0 AND i.id <> $3 LIMIT 1",
    )
    .bind(me)
    .bind(uuid(&club))
    .bind(bill)
    .fetch_one(&place.pool)
    .await
    .expect("a bill waits for whoever comes in");
    let paid = a.mine("POST", "/payments", one(other, minor)).await;
    assert_eq!((paid.status.as_u16(), paid.body["state"].as_str()), (200, Some("paid")), "{:?}", paid.body);
    let standing = |id: Uuid| sqlx::query_scalar::<_, i64>("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(id).fetch_one(&place.pool);
    assert_eq!((standing(other).await.unwrap(), standing(bill).await.unwrap()), (0, open));

    // Once the club has kept the bill, it is owed and paid like any other.
    let kept = a.staff("POST", &format!("/v1/invoices/{bill}/keep"), json!({})).await;
    assert_eq!(kept.status, 200, "{:?}", kept.body);
    let paid = a.mine("POST", "/payments", one(bill, open)).await;
    assert_eq!((paid.status.as_u16(), paid.body["state"].as_str()), (200, Some("paid")), "{:?}", paid.body);
    assert_eq!(standing(bill).await.unwrap(), 0);
    end(&main).await;
}

/// A class later this week that the member and the children could all have, with nobody in it and this many places.
async fn for_all(a: &mut Visitor, place: &App, places: i32) -> (Value, Vec<Value>) {
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let days = a.get(&format!("/classes?club_id={club}")).await;
    let has = a.get("/bookings?limit=100").await.to_string();
    let me = a.get("").await["id"].clone();
    for c in days["classes"].as_array().unwrap().iter().filter(|c| c["state"] == "open" && later(c) && !has.contains(c["id"].as_str().unwrap())) {
        let cover = a.get(&format!("/classes/{}/cover", c["id"].as_str().unwrap())).await;
        let free: Vec<Value> = cover.as_array().unwrap().iter().filter(|p| p["covered"] == true).map(|p| p["person_id"].clone()).collect();
        if free.len() < 2 || !free.contains(&me) {
            continue;
        }
        sqlx::query("UPDATE bookings.session SET capacity = taken + $2, waitlist_size = 0 WHERE id = $1")
            .bind(uuid(&c["id"]))
            .bind(places)
            .execute(&place.pool)
            .await
            .unwrap();
        return (c.clone(), free);
    }
    // Why not, for each of them, so that a red run says what stands in the way.
    let mut why = Vec::new();
    for c in days["classes"].as_array().unwrap().iter().filter(|c| c["min_age"].is_null()) {
        let cover = a.get(&format!("/classes/{}/cover", c["id"].as_str().unwrap())).await;
        why.push(json!([c["name"], c["starts_at"], c["state"], cover]));
    }
    panic!("no class this week is for a parent and a child: {}", json!(why))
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_home_of_a_member_has_what_it_shows(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let me = a.get("").await["id"].clone();
    let place = a.place(&main).await;

    // The hours and the address the club published. What only stands in a draft is not told.
    let today = a.get(&format!("/clubs/{club}/today")).await;
    assert!(today["address"].is_string() && (today["closed"] == true || !today["hours"].as_array().unwrap().is_empty()), "{today:?}");
    sqlx::query(
        "UPDATE catalog.draft SET body = body || '{\"address\": \"Not yet said\"}' WHERE item_id IN (SELECT id FROM catalog.item WHERE kind = 'club_details')",
    )
    .execute(&place.pool)
    .await
    .unwrap();
    assert_eq!(a.get(&format!("/clubs/{club}/today")).await, today);

    // The next payment is the one the staff read for the same membership.
    let mut paid = 0;
    for m in a.get("/memberships").await.as_array().unwrap() {
        let staff = a.staff("GET", &format!("/v1/memberships/{}", m["id"].as_str().unwrap()), Value::Null).await;
        assert_eq!(staff.status, 200, "{:?}", staff.body);
        if !m["next_payment"].is_null() {
            paid += 1;
            assert_eq!(m["next_payment"]["on"], staff.body["outlook"]["next_payment"]["on"], "{:?}", staff.body);
            assert_eq!(m["next_payment"]["amount"]["amount_minor"], staff.body["outlook"]["next_payment"]["amount_minor"]);
        }
    }
    assert!(paid > 0, "the member of the demo pays for a membership");

    // What they usually take was counted, and none of it is booked already.
    let usual = a.get("/usual-classes").await;
    let usual = usual.as_array().unwrap();
    let has: Vec<Value> = a.get("/bookings?limit=100").await["bookings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["person_id"] == me && b["state"] != "cancelled")
        .map(|b| b["class_id"].clone())
        .collect();
    assert!(!usual.is_empty() && usual.len() <= 4, "{usual:?} for {}", came_to(&place, uuid(&me)).await);
    for u in usual {
        assert!(!has.contains(&u["class"]["id"]) && u["club_id"] == json!(club), "{u:?}");
        let came: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.person_id = $1 AND b.state = 'attended' AND s.activity_id = (SELECT activity_id FROM bookings.session WHERE id = $2)")
            .bind(uuid(&me))
            .bind(uuid(&u["class"]["id"]))
            .fetch_one(&place.pool)
            .await
            .unwrap();
        assert!(came >= 2, "{u:?}");
    }
    sqlx::query("UPDATE bookings.booking SET state = 'no_show' WHERE person_id = $1 AND state = 'attended'")
        .bind(uuid(&me))
        .execute(&place.pool)
        .await
        .unwrap();
    assert_eq!(a.get("/usual-classes").await, json!([]));
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_parent_books_for_several_one_by_one(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    a.member().await;
    let me = a.get("").await["id"].clone();
    let place = a.place(&main).await;
    // Of a person who may not come: covered false, with the reason a page shows, and the same as the booking says.
    let (class, free) = for_all(&mut a, &place, 2).await;
    let id = class["id"].as_str().unwrap().to_string();
    let child = free.iter().find(|p| **p != me).cloned().unwrap();
    let cover = a.get(&format!("/classes/{id}/cover")).await;
    assert!(cover.as_array().unwrap().iter().all(|p| p["covered"] == p["by"].is_string() && p["covered"] == p["why"].is_null()), "{cover:?}");
    assert_eq!(cover[0]["person_id"], me);
    sqlx::query("INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, '{book}', 'Shouted at Quillon', current_date - 2, '{}')")
        .bind(uuid(&child))
        .execute(&place.pool)
        .await
        .unwrap();
    let cover = a.get(&format!("/classes/{id}/cover")).await;
    let its = cover.as_array().unwrap().iter().find(|p| p["person_id"] == child).unwrap();
    assert!(its["covered"] == false && !cover.to_string().contains("Quillon"), "{cover:?}");

    // One gets in and one does not, and the one who did keeps the place.
    let in_it = a.mine("POST", "/bookings", json!({ "class_id": id })).await;
    assert_eq!((in_it.status.as_u16(), &in_it.body["state"]), (201, &json!("booked")), "{:?}", in_it.body);
    let no = a.mine("POST", "/bookings", json!({ "class_id": id, "person_id": child })).await;
    assert_eq!((no.status.as_u16(), &no.body["detail"]), (409, &its["why"]), "{:?}", no.body);
    let places = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM bookings.booking WHERE session_id = $1 AND person_id = ANY($2) AND state = 'booked'")
            .bind(uuid(&class["id"]))
            .bind([uuid(&me), uuid(&child)])
            .fetch_one(&place.pool)
            .await
            .unwrap()
    };
    assert_eq!(places().await, 1);
    // Pressed twice, it is one place.
    assert_eq!(a.mine("POST", "/bookings", json!({ "class_id": id })).await.status, 409);
    assert_eq!(places().await, 1);

    // The last place, and two of them want it.
    a.mine("DELETE", &format!("/bookings/{}", in_it.body["id"].as_str().unwrap()), Value::Null).await;
    sqlx::query("DELETE FROM people.block WHERE person_id = $1").bind(uuid(&child)).execute(&place.pool).await.unwrap();
    sqlx::query("UPDATE bookings.session SET capacity = taken + 1, waitlist_size = 0 WHERE id = $1")
        .bind(uuid(&class["id"]))
        .execute(&place.pool)
        .await
        .unwrap();
    let first = a.mine("POST", "/bookings", json!({ "class_id": id })).await;
    let second = a.mine("POST", "/bookings", json!({ "class_id": id, "person_id": child })).await;
    assert_eq!((first.status.as_u16(), second.status.as_u16()), (201, 409), "{:?}", second.body);
    assert!(second.body["detail"].as_str().unwrap().len() > 10);
    assert_eq!(places().await, 1);
    end(&main).await;
}

/// A class asks for a paper. The member reads so, signs it from there and books, for themselves and for a child.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_signs_what_a_class_asks_for_and_books_it(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo).await;
    let club = a.member().await.body["club"]["id"].as_str().unwrap().to_string();
    let me = a.get("").await["id"].clone();
    let child = a.get("/household").await[0]["id"].clone();
    let place = a.place(&main).await;
    let days = a.get(&format!("/classes?club_id={club}")).await;
    let mut asked = None;
    for c in days["classes"].as_array().unwrap().iter().filter(|c| c["state"] == "open" && later(c)) {
        // One they can have without the paper, so that nothing else stands in the way.
        let booked = a.mine("POST", "/bookings", json!({ "class_id": c["id"] })).await;
        if booked.status == 201 {
            asked = Some((c["id"].clone(), booked.body));
            break;
        }
    }
    let (class, booked) = asked.expect("the member can book something this week");
    sqlx::query("UPDATE bookings.activity SET document_needed = 'House rules', min_age = NULL, max_age = NULL WHERE id = (SELECT activity_id FROM bookings.session WHERE id = $1)")
        .bind(uuid(&class))
        .execute(&place.pool)
        .await
        .unwrap();
    // Asked for after they booked, it waits under their papers, and says which class it is for.
    let waits = a.get("/documents").await;
    let paper = waits.as_array().unwrap().iter().find(|p| p["title"] == "House rules" && p["person_id"] == me).unwrap_or_else(|| panic!("{waits:?}"));
    let mine = a.get("/bookings?limit=100").await;
    let first = mine["bookings"].as_array().unwrap().iter().find(|b| b["person_id"] == me && b["starts_at"] == paper["before"]["starts_at"]);
    assert_eq!((first.map(|b| &b["name"]), &paper["at_door"]), (Some(&booked["name"]), &json!(false)), "{paper:?}");
    assert_eq!(a.mine("DELETE", &format!("/bookings/{}", booked["id"].as_str().unwrap()), Value::Null).await.status, 200);
    for who in [&me, &child] {
        let ask = json!({ "class_id": class, "person_id": who });
        let no = a.mine("POST", "/bookings", ask.clone()).await;
        assert_eq!(
            (no.status.as_u16(), &no.body["type"], &no.body["detail"]),
            (409, &json!("sign_first"), &json!("There is a paper to sign before this class.")),
            "{:?}",
            no.body
        );
        let cover = a.get(&format!("/classes/{}/cover", class.as_str().unwrap())).await;
        let theirs = cover.as_array().unwrap().iter().find(|c| c["person_id"] == *who).unwrap();
        assert_eq!((&theirs["covered"], &theirs["sign_first"]), (&json!(true), &json!(["House rules"])), "{cover:?}");
        let link = a.mine("POST", "/sign-links", ask.clone()).await;
        assert_eq!(link.status, 201, "{:?}", link.body);
        let code = link.body["url"].as_str().unwrap().strip_prefix("/my/sign#").unwrap().to_string();
        let page = Client::new(&place).with("x-harbor-request", "1").with("x-harbor-link", &code);
        common::desk::agrees(&page).await;
        let papers = page.get("/v1/sign").await.body["papers"].as_array().unwrap().clone();
        let paper = papers.iter().find(|p| p["title"] == "House rules" && p["person_id"] == *who).unwrap_or_else(|| panic!("{papers:?}"));
        let signs = json!({ "person_id": who, "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "June Harrow", "agreed": true, "may_sign": true });
        let signed = page.send("POST", "/v1/sign", Some(signs)).await;
        assert_eq!(signed.status, 200, "{:?}", signed.body);
        let booked = a.mine("POST", "/bookings", ask).await;
        assert!(booked.status == 201 || booked.body["type"] != "sign_first", "{:?}", booked.body);
        if *who == me {
            assert_eq!(booked.status, 201, "{:?}", booked.body);
        }
    }
    let elsewhere = a.mine("POST", "/sign-links", json!({ "person_id": me, "class_id": Uuid::now_v7() })).await;
    assert_eq!(elsewhere.status, 404, "{:?}", elsewhere.body);
    end(&main).await;
}
