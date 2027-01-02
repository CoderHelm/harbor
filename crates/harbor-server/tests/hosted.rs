//! The demo: a database for each visitor, and nothing that reaches from one into another.
#![allow(clippy::unwrap_used)]

mod common;
#[allow(dead_code)]
mod routes;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, header};
use chrono::{DateTime, Utc};
use common::{Client, Reply, actor, app, folder, with_key};
use harbor::address::{Address, EDGE_RAN, EDGE_SAW};
use harbor::app::{App, Job, Work};
use harbor::demo;
use harbor::demo_desk;
use harbor::demo_memberships::WAITING;
use harbor::hosted::front::{self, Demo};
use harbor::hosted::keeper::keep;
use harbor::hosted::{Limits, Places};
use harbor::imports::run_folder;
use harbor::outside::ALLOW_PRIVATE;
use http_body_util::BodyExt;
use routes::Asks::{Both, May, PersonOnly};
use routes::NOBODY;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

fn limits() -> Limits {
    Limits { copies: 6, from_one_address: 6, ready: 2, people: 60, ..Limits::default() }
}

/// A browser that keeps its cookies.
struct Visitor {
    demo: Arc<Demo>,
    address: String,
    cookies: Vec<(String, String)>,
    extra: Vec<(String, String)>,
}

impl Visitor {
    fn new(demo: &Arc<Demo>, address: &str) -> Self {
        Self { demo: demo.clone(), address: address.into(), cookies: vec![], extra: vec![] }
    }

    async fn raw(&mut self, method: &str, path: &str, kind: &str, body: Vec<u8>) -> Reply {
        let mut r = Request::builder().method(method).uri(path).header("x-harbor-request", "1").header("content-type", kind);
        if !self.cookies.is_empty() {
            r = r.header(header::COOKIE, self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; "));
        }
        for (n, v) in &self.extra {
            r = r.header(n, v);
        }
        let mut r = r.body(Body::from(body)).unwrap();
        r.extensions_mut().insert(Address(self.address.clone()));
        let (parts, body) = front::router(self.demo.clone()).oneshot(r).await.unwrap().into_parts();
        for cookie in parts.headers.get_all(header::SET_COOKIE) {
            let (name, value) = cookie.to_str().unwrap().split(';').next().unwrap().split_once('=').unwrap();
            self.cookies.retain(|c| c.0 != name);
            self.cookies.push((name.into(), value.into()));
        }
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        Reply { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes }
    }
    async fn send(&mut self, method: &str, path: &str, body: Value) -> Reply {
        self.raw(method, path, "application/json", body.to_string().into_bytes()).await
    }
    async fn get(&mut self, path: &str) -> Reply {
        self.raw("GET", path, "application/json", vec![]).await
    }
    fn cookie(&self, name: &str) -> String {
        self.cookies.iter().find(|c| c.0 == name).unwrap().1.clone()
    }
    async fn enter(&mut self) -> &mut Self {
        let reply = self.send("POST", "/v1/demo", json!({})).await;
        assert_eq!((reply.status.as_u16(), reply.body["state"].as_str()), (200, Some("ready")), "{:?}", reply.body);
        self
    }
    /// The database and folder this visitor was given. Only the test may ask.
    async fn place(&self, main: &App) -> App {
        let places = Places::new(main.clone(), 2, 1);
        places.app(places.find(&self.cookie("harbor-visit")).await.unwrap().unwrap())
    }
}

/// The databases a test made are its own to remove.
async fn end(main: &App) {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.place").fetch_all(&main.pool).await.unwrap();
    for name in names {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))).execute(&main.pool).await.unwrap();
    }
}

async fn databases(main: &App, names: &[String]) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM pg_database WHERE datname = ANY($1)").bind(names).fetch_one(&main.pool).await.unwrap()
}

async fn job(demo: &Demo, place: &App, job: Job) {
    // As the worker does it: the file's name says whose job it is.
    let name = &place.place.as_ref().unwrap().name;
    let copy = demo.of_job(&format!("jobs/{name}/{}.json", Uuid::now_v7())).await.unwrap().unwrap();
    common::program(&copy).await.run(job, None).await.unwrap();
}

/// Everything at the same moment, as a crowd does it.
async fn join_all<T: Send + 'static>(work: impl Iterator<Item = impl Future<Output = T> + Send + 'static>) -> Vec<T> {
    let mut set = tokio::task::JoinSet::new();
    work.for_each(|w| {
        set.spawn(w);
    });
    set.join_all().await
}

fn id(reply: &Reply) -> Uuid {
    reply.body["id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_reaches_into_anothers_copy(pool: PgPool) {
    let main = app(pool);
    if !each_has_their_own(&main).await {
        assert!(each_has_their_own(&main).await, "two days began within minutes");
    }
    end(&main).await;
}

/// False when the demo's next day began before the last visitor came. That one has the data of another day, so nothing can be compared.
async fn each_has_their_own(main: &App) -> bool {
    let day = keep(main, &limits(), true).await.unwrap().day;
    let demo = Demo::new(main.clone(), limits(), 2, 1);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let (of_a, of_b) = (a.place(main).await, b.place(main).await);
    assert_ne!(of_a.place.as_ref().unwrap().name, of_b.place.as_ref().unwrap().name);
    assert_eq!(a.get("/v1/session").await.body["name"], "Grace Lin");

    // What is typed.
    let made = a.send("POST", "/v1/people", json!({ "first_name": "Quillon", "last_name": "Zebedee" })).await;
    assert_eq!(made.status, 201, "{:?}", made.body);
    let person = id(&made);
    assert_eq!(a.get(&format!("/v1/people/{person}")).await.status, 200);
    assert_eq!(b.get(&format!("/v1/people/{person}")).await.status, 404);
    assert_eq!(a.get("/v1/people?search=Quillon").await.body["people"][0]["last_name"], "Zebedee");
    assert_eq!(b.get("/v1/people?search=Quillon").await.body["people"], json!([]));
    assert!(!String::from_utf8(b.get("/v1/audit-log").await.bytes).unwrap().contains(&person.to_string()));

    // Sessions. One works only together with the copy it was made in.
    let mut mixed = Visitor::new(&demo, "192.0.2.3");
    mixed.cookies = vec![("harbor".into(), a.cookie("harbor"))];
    assert_eq!(mixed.get("/v1/session").await.status, 401);
    mixed.cookies.push(("harbor-visit".into(), b.cookie("harbor-visit")));
    assert_eq!(mixed.get("/v1/session").await.status, 401);
    // The name of a copy opens nothing, wherever it is written.
    let name = of_a.place.as_ref().unwrap().name.clone();
    mixed.cookies = vec![("harbor".into(), a.cookie("harbor")), ("harbor-visit".into(), name.clone())];
    mixed.extra = vec![("host".into(), format!("{name}.example.com")), ("x-harbor-place".into(), name.clone())];
    assert_eq!(mixed.get(&format!("/v1/session?place={name}")).await.status, 401);

    // Keys. None can be made in a copy, so the test opens the lock first.
    sqlx::query("ALTER TABLE platform.api_key DISABLE TRIGGER closed_in_the_demo").execute(&of_a.pool).await.unwrap();
    let key = harbor::auth::create_key(&of_a.pool, "test", &["people.read".into()]).await.unwrap();
    let mut keyed = Visitor::new(&demo, "192.0.2.4");
    keyed.extra = vec![("x-api-key".into(), key)];
    assert_eq!(keyed.get("/v1/people").await.status, 401);
    keyed.cookies = vec![("harbor-visit".into(), b.cookie("harbor-visit"))];
    assert_eq!(keyed.get("/v1/people").await.status, 401);
    keyed.cookies = vec![("harbor-visit".into(), a.cookie("harbor-visit"))];
    assert_eq!(keyed.get("/v1/people").await.status, 200);

    // Files and the jobs that read them.
    let sheet = b"Member,First,Last,Joined\n1,Wystan,Umberleigh,2024-02-03\n".to_vec();
    let import = a.send("POST", "/v1/imports", json!({ "files": [{ "name": "members.csv", "size": sheet.len() }] })).await;
    let url = import.body["files"][0]["url"].as_str().unwrap().to_string();
    assert_eq!(b.raw("PUT", &url, "application/octet-stream", sheet.clone()).await.status, 404);
    assert_eq!(a.raw("PUT", &url, "application/octet-stream", sheet.clone()).await.status, 204);
    let import = id(&import);
    assert_eq!(b.send("POST", &format!("/v1/imports/{import}/check"), json!({})).await.status, 404);
    assert_eq!(a.send("POST", &format!("/v1/imports/{import}/check"), json!({})).await.status, 202);
    assert_eq!(main.files.get(&format!("imports/{name}/{import}/0")).await.unwrap().unwrap(), sheet);
    assert_eq!(main.files.get(&format!("imports/{import}/0")).await.unwrap(), None);
    // A job in the other's name finds nothing there.
    common::program(&demo.of_job(&format!("jobs/{}/1.json", of_b.place.as_ref().unwrap().name)).await.unwrap().unwrap())
        .await
        .run(Job::Check(import), None)
        .await
        .ok();
    assert_eq!(a.get(&format!("/v1/imports/{import}")).await.body["state"], "checking");
    job(&demo, &of_a, Job::Check(import)).await;
    assert_eq!(a.get(&format!("/v1/imports/{import}")).await.body["state"], "mapping");
    for path in ["", "/mapping", "/problems", "/problems.csv"] {
        // The same answer as for an import that never was.
        let (theirs, none) = (b.get(&format!("/v1/imports/{import}{path}")).await, b.get(&format!("/v1/imports/{}{path}", Uuid::nil())).await);
        assert_eq!((theirs.status, theirs.bytes), (none.status, none.bytes), "{path}");
    }
    for key in [
        "jobs/1.json",
        "jobs/x/1.json",
        "jobs//1.json",
        "exports/x/1.json",
        "jobs/../jobs/1.json",
        &format!("jobs/{name}/more/1.json"),
        &format!("jobs/{name}"),
    ] {
        assert!(demo.of_job(key).await.unwrap().is_none(), "{key}");
    }

    // The schedule, and a coach's photo.
    let club = |clubs: &Reply| clubs.body.as_array().unwrap().iter().find(|c| c["name"] == "Tidewater Harbour").unwrap()["id"].as_str().unwrap().to_string();
    let today = common::day();
    let week = format!("/v1/schedule?club_id={}&from={}&to={}", club(&a.get("/v1/clubs").await), today + chrono::Days::new(1), today + chrono::Days::new(6));
    let before = a.get(&week).await.body["sessions"].clone();
    let session = before.as_array().unwrap().iter().find(|s| s["state"] == "published").unwrap()["id"].as_str().unwrap().to_string();
    let cancelled = a.send("POST", &format!("/v1/schedule/sessions/{session}/cancel"), json!({ "reason": "The room is being painted." })).await;
    assert_eq!(cancelled.status, 200, "{:?}", cancelled.body);
    assert_ne!(a.get(&week).await.body["sessions"], before);
    assert_eq!(b.get(&week).await.body["sessions"], before);
    let coach = a.get("/v1/instructors").await.body[0]["id"].as_str().unwrap().to_string();
    let photo = format!("/v1/instructors/{coach}/photo");
    assert_eq!(a.raw("PUT", &photo, "image/png", b"\x89PNG mine".to_vec()).await.status, 422);
    assert_eq!(a.raw("PUT", &photo, "image/jpeg", common::phone_picture()).await.status, 204);
    let kept = a.get(&photo).await.bytes;
    assert_eq!((kept.starts_with(&[0xFF, 0xD8, 0xFF]), common::holds(&kept, common::TAKEN_WITH), common::holds(&kept, b"Exif")), (true, false, false));
    assert_eq!(b.get(&photo).await.status, 404);
    // Companies, whose people have memberships that they help pay.
    let companies = b.get("/v1/companies").await.body.clone();
    let mut names: Vec<&str> = companies.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Gannet Ferries", "Lantern and Sons", "Saltmarsh District School", "Tern & Quill Architects"], "what every copy begins with");
    assert_eq!(a.send("POST", "/v1/companies", json!({ "name": "Zebedee and Sons" })).await.status, 201);
    assert_eq!(a.get("/v1/companies").await.body.as_array().unwrap().len(), 5);
    assert_eq!(b.get("/v1/companies").await.body, companies);
    // Whoever comes next finds everything as it was.
    if keep(main, &limits(), false).await.unwrap().day != day {
        return false;
    }
    let mut next = Visitor::new(&demo, "192.0.2.5");
    next.enter().await;
    assert_eq!(next.get(&week).await.body["sessions"], before);
    assert_eq!(next.get(&photo).await.status, 404);
    assert_eq!(next.get("/v1/companies").await.body, companies);

    // Copies of everything.
    let export = id(&a.send("POST", "/v1/exports", json!({})).await);
    job(&demo, &of_a, Job::Export(export)).await;
    let link = a.get(&format!("/v1/exports/{export}")).await.body["url"].as_str().unwrap().to_string();
    let zip = a.get(&link).await;
    assert_eq!((zip.status.as_u16(), &zip.bytes[..2]), (200, &b"PK"[..]));
    assert_eq!(b.get(&link).await.status, 404);
    assert_eq!(b.get(&format!("/v1/exports/{export}")).await.status, 404);

    // Events are saved with the change and go nowhere.
    let events = "SELECT count(*) FROM platform.outbox_event WHERE subject_id = $1";
    let of = async |app: &App| sqlx::query_scalar::<_, i64>(events).bind(person).fetch_one(&app.pool).await.unwrap();
    assert_eq!((of(&of_a).await, of(&of_b).await), (1, 0));
    of_a.publish().await;
    let harbor::files::Files::Folder(folder) = &main.files else { unreachable!() };
    assert!(!folder.join("events").exists());
    assert!(of_a.files.put("events/1.json", vec![]).await.is_err());
    true
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_visitor_sees_the_invented_pictures_and_adds_their_own(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 2);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let shown = |reply: &Reply| {
        assert_eq!((reply.status.as_u16(), reply.headers["content-type"].to_str().unwrap()), (200, "image/jpeg"));
        let picture = image::load_from_memory(&reply.bytes).unwrap();
        (picture.width(), picture.height())
    };
    let page = a.get("/v1/content/images").await.body;
    assert_eq!(page["largest"], 5_000_000);
    let library = page["images"].as_array().unwrap().clone();
    assert!(!library.is_empty());
    for i in &library {
        let size = (i["width"].as_u64().unwrap() as u32, i["height"].as_u64().unwrap() as u32);
        for width in [320, 1600] {
            assert_eq!(shown(&a.get(&format!("/v1/content/images/{}/{width}", i["id"].as_str().unwrap())).await), size);
        }
    }
    // As a website shows it, with a plan that is published.
    let plans = a.get("/v1/content?kind=plan").await.body["items"].as_array().unwrap().clone();
    let picture = plans.iter().filter(|p| p["live"] == true).find_map(|p| p["image"].as_str()).unwrap().to_string();
    for visitor in [&mut a, &mut b] {
        shown(&visitor.get(&format!("/v1/published/images/{picture}/800")).await);
    }
    // They are read from the program, so none of them is a file.
    let harbor::files::Files::Folder(folder) = &main.files else { unreachable!() };
    assert!(!folder.join("images").exists());

    // One of their own is kept, for them alone.
    let mut own = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(40, 20, image::Rgb([12, 90, 90])).write_to(&mut own, image::ImageFormat::Png).unwrap();
    let own = own.into_inner();
    let ask = |size: usize| json!({ "name": "mine.png", "size": size, "alt": "A lane marker" });
    let made = a.send("POST", "/v1/content/images", ask(own.len())).await;
    assert_eq!(made.status, 201, "{:?}", made.body);
    assert_eq!(a.raw("PUT", made.body["url"].as_str().unwrap(), "application/octet-stream", own).await.status, 204);
    let mine = format!("/v1/content/images/{}", id(&made));
    let done = a.send("POST", &format!("{mine}/finish"), json!({})).await;
    assert_eq!(done.status, 200, "{:?}", done.body);
    assert_eq!(shown(&a.get(&format!("{mine}/320")).await), (40, 20));
    assert_eq!(b.get(&format!("{mine}/320")).await.status, 404);
    assert_eq!(b.get("/v1/content/images").await.body["images"].as_array().unwrap().len(), library.len());

    // A copy takes ten small ones and no more.
    assert_eq!(a.send("POST", "/v1/content/images", ask(5_000_001)).await.status, 422);
    for _ in 1..10 {
        assert_eq!(a.send("POST", "/v1/content/images", ask(100)).await.status, 201);
    }
    assert_eq!(a.send("POST", "/v1/content/images", ask(100)).await.status, 409);
    assert_eq!(b.send("POST", "/v1/content/images", ask(100)).await.status, 201);
    end(&main).await;
}

/// What the screens say at check-in can be tried in a copy, with pictures of that copy only.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_check_in_screens_can_be_tried_in_a_copy(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let (of_a, of_b) = (a.place(&main).await, b.place(&main).await);
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club ORDER BY name LIMIT 1").fetch_one(&of_a.pool).await.unwrap();
    let path = format!("/v1/access/screens?club_id={club}");
    let first = a.get(&path).await;
    assert_eq!((first.status.as_u16(), &first.body["own"]), (200, &json!(false)), "{}", first.body);
    let theirs = b.get(&path).await.body;

    // A picture only the other visitor has.
    let elsewhere = Uuid::now_v7();
    let add = "INSERT INTO catalog.image (id, name, alt, state, size_bytes, width, height, added_by) VALUES ($1, 'mine.png', 'A lane marker', 'ready', 100, 40, 20, '{}')";
    sqlx::query(add).bind(elsewhere).execute(&of_b.pool).await.unwrap();
    let own = a.get("/v1/content/images").await.body["images"][0]["id"].clone();
    let key = || vec![("idempotency-key".to_string(), Uuid::now_v7().to_string())];
    let wants = |logo: Value| {
        let settings = json!({ "words": { "waiting": "Hold your card here" }, "answers": "strong", "accent": "teal", "logo": logo });
        json!({ "club_id": club, "version": first.body["version"], "settings": settings })
    };
    a.extra = key();
    let refused = a.send("PUT", "/v1/access/screens", wants(json!(elsewhere))).await;
    assert_eq!((refused.status.as_u16(), &refused.body["field"]), (422, &json!("logo")), "{}", refused.body);
    a.extra = key();
    let saved = a.send("PUT", "/v1/access/screens", wants(own.clone())).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    a.extra.clear();
    let now = a.get(&path).await.body;
    assert_eq!((&now["own"], &now["settings"]["logo"]), (&json!(true), &own), "{now}");
    assert_eq!((&now["settings"]["words"]["waiting"], &now["settings"]["answers"]), (&json!("Hold your card here"), &json!("strong")));
    assert_eq!(b.get(&path).await.body, theirs);

    a.extra = key();
    let back = a.send("POST", "/v1/access/screens/follow", json!({ "club_id": club, "version": now["version"] })).await;
    assert_eq!(back.status, 200, "{}", back.body);
    a.extra.clear();
    let after = a.get(&path).await.body;
    assert_eq!((&after["own"], &after["settings"]), (&json!(false), &first.body["settings"]));
    assert_eq!(b.get(&path).await.body, theirs);
    end(&main).await;
}

/// Whoever checks in at the scan screen of a copy is seen there with the drawn face that the desk shows, and only in that copy.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_scan_screen_of_a_copy_shows_the_drawn_photos(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club ORDER BY name LIMIT 1").fetch_one(&a.place(&main).await.pool).await.unwrap();
    let people = a.get(&format!("/v1/people?club_id={club}&standing=active&limit=50")).await.body;
    let mut shown = None;
    for person in people["people"].as_array().unwrap() {
        let id = person["id"].as_str().unwrap();
        let code = a.get(&format!("/v1/people/{id}/entry-code")).await.body["code"].clone();
        a.extra = vec![("idempotency-key".to_string(), Uuid::now_v7().to_string())];
        let said = a.send("POST", "/v1/desk/screen/scan", json!({ "club_id": club, "text": code })).await;
        a.extra.clear();
        assert_eq!(said.status, 200, "{}", said.body);
        if let Some(entry) = said.body["photo"].as_str() {
            shown = Some((id.to_string(), entry.to_string()));
            break;
        }
    }
    let (person, entry) = shown.expect("a grown up with a photo checks in");
    let path = format!("/v1/desk/screen/photos/{entry}");
    let (screen, desk) = (a.get(&path).await, a.get(&format!("/v1/people/{person}/photo")).await);
    assert_eq!((screen.status.as_u16(), desk.status.as_u16()), (200, 200), "{}", screen.body);
    assert!(screen.bytes.starts_with(b"<svg") && screen.bytes == desk.bytes);
    assert_eq!(b.get(&path).await.status, 404);
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_ends_on_time_and_leaves_nothing(pool: PgPool) {
    let main = app(pool);
    let small = Limits { ready: 1, ..limits() };
    keep(&main, &small, true).await.unwrap();
    let demo = Demo::new(main.clone(), small.clone(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    // The only spare is gone, so the next one waits for a new one to be made.
    let waits = b.send("POST", "/v1/demo", json!({})).await;
    assert_eq!((waits.status.as_u16(), waits.body["state"].as_str()), (202, Some("making")));
    assert!(b.cookies.is_empty());
    let next = keep(&main, &small, false).await.unwrap();
    assert!(!next.is_due(chrono::Utc::now()) && next.is_due(chrono::Utc::now() + chrono::Duration::hours(4)));
    b.enter().await;

    let of_a = a.place(&main).await;
    let name = of_a.place.as_ref().unwrap().name.clone();
    of_a.files.put("imports/1/0", b"typed".to_vec()).await.unwrap();
    of_a.files.put("exports/1.zip", b"typed".to_vec()).await.unwrap();
    of_a.files.put("photos/1", b"typed".to_vec()).await.unwrap();
    of_a.files.keep("documents/signed/1.pdf", b"typed".to_vec(), chrono::Utc::now() + chrono::Duration::days(365)).await.unwrap();
    // Coming back is the same copy, also after signing out.
    a.send("DELETE", "/v1/session", json!({})).await;
    assert_eq!(a.get("/v1/session").await.status, 401);
    a.enter().await;
    assert_eq!(a.place(&main).await.place.as_ref().unwrap().name, name);

    sqlx::query("UPDATE platform.place SET ends_at = now() - interval '1 second' WHERE name = $1").bind(&name).execute(&main.pool).await.unwrap();
    // Closed at once, before anything has been removed.
    assert_eq!(a.get("/v1/session").await.status, 401);
    assert_eq!(a.get("/v1/demo").await.status, 401);
    assert!(demo.of_job(&format!("jobs/{name}/1.json")).await.unwrap().is_none());
    // One whose making was cut off goes too.
    sqlx::query("INSERT INTO platform.place (name, state, made_on) VALUES ('harbor_demo_0123456789abcdef', 'making', current_date)")
        .execute(&main.pool)
        .await
        .unwrap();
    sqlx::query("CREATE DATABASE harbor_demo_0123456789abcdef").execute(&main.pool).await.unwrap();
    let gone = [name.clone(), "harbor_demo_0123456789abcdef".into()];
    assert_eq!(databases(&main, &gone).await, 2);
    // Two at once, as a second notice from a queue would do.
    let (one, two) = tokio::join!(keep(&main, &small, false), keep(&main, &small, false));
    assert_eq!(one.unwrap(), two.unwrap());
    assert_eq!(databases(&main, &gone).await, 0);
    assert_eq!(main.files.get(&format!("imports/{name}/1/0")).await.unwrap(), None);
    assert_eq!(main.files.get(&format!("exports/{name}/1.zip")).await.unwrap(), None);
    assert_eq!(main.files.get(&format!("photos/{name}/1")).await.unwrap(), None);
    assert_eq!(main.files.get(&format!("documents/{name}/signed/1.pdf")).await.unwrap(), None);
    assert_eq!(b.get("/v1/session").await.status, 200);

    // The next morning there is new data. Who is inside stays inside.
    let template: String =
        sqlx::query_scalar("UPDATE platform.place SET made_on = made_on - 1 WHERE state = 'template' RETURNING name").fetch_one(&main.pool).await.unwrap();
    keep(&main, &small, false).await.unwrap();
    assert_eq!(databases(&main, &[template]).await, 0);
    assert_eq!(b.get("/v1/session").await.status, 200);
    // A new release ends every copy, because its program may not fit the old ones.
    keep(&main, &small, true).await.unwrap();
    assert_eq!(b.get("/v1/session").await.status, 401);
    let kinds: Vec<String> = sqlx::query_scalar("SELECT state FROM platform.place ORDER BY state").fetch_all(&main.pool).await.unwrap();
    assert_eq!(kinds, ["spare", "template"]);
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_limits_hold_when_everybody_comes_at_once(pool: PgPool) {
    let main = app(pool);
    let small = Limits { copies: 3, from_one_address: 2, ready: 3, people: 60, ..Limits::default() };
    keep(&main, &small, true).await.unwrap();
    let demo = Demo::new(main.clone(), small, 2, 4);
    let all = |addresses: Vec<String>| {
        join_all(addresses.into_iter().map(|address| {
            let mut v = Visitor::new(&demo, &address);
            async move { (v.send("POST", "/v1/demo", json!({})).await, v) }
        }))
    };
    let count = |replies: &[(Reply, Visitor)], state: &str| replies.iter().filter(|r| r.0.body["state"] == state).count();

    let one_home = all((0..8).map(|n| format!("2001:db8:1:2::{n}")).collect()).await;
    assert_eq!((count(&one_home, "ready"), count(&one_home, "enough")), (2, 6));
    let many = all((0..10).map(|n| format!("192.0.2.{n}")).collect()).await;
    assert_eq!((count(&many, "ready"), count(&many, "full")), (1, 9));
    let full = many.iter().find(|r| r.0.body["state"] == "full").unwrap();
    assert_eq!(full.0.status, 503);
    assert!(full.0.body["next_at"].is_string());
    let mut names = HashSet::new();
    for (_, visitor) in one_home.iter().chain(&many).filter(|r| r.0.status == 200) {
        names.insert(visitor.place(&main).await.place.unwrap().name.clone());
    }
    assert_eq!(names.len(), 3);
    // An address is kept only as a hash.
    let kept: Vec<String> = sqlx::query_scalar("SELECT to_jsonb(p)::text FROM platform.place p").fetch_all(&main.pool).await.unwrap();
    assert!(!kept.iter().any(|row| row.contains("192.0.2") || row.contains("2001:")));
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_visitor_cannot_do_more_than_a_demo_needs(pool: PgPool) {
    let main = app(pool);
    let small = Limits { ready: 1, ..limits() };
    keep(&main, &small, true).await.unwrap();
    let demo = Demo::new(main.clone(), small, 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    // Another site's page cannot start a visit or change who somebody is.
    let r = Request::post("/v1/demo").body(Body::empty()).unwrap();
    assert_eq!(front::router(demo.clone()).oneshot(r).await.unwrap().status(), 403);
    a.enter().await;
    for path in ["/v1/session", "/v1/session/begin", "/v1/session/return", "/v1/session/lock", "/v1/updates"] {
        assert_eq!(a.send("POST", path, json!({ "token": "x", "version": "v9.9.9" })).await.status, 403, "{path}");
    }
    main.files.put("updates/status.json", br#"{"running":"v0.1.0","can_update":true}"#.to_vec()).await.unwrap();
    assert_eq!(a.get("/v1/updates").await.body["can_update"], false);

    let files = |n: usize, size: i64| json!({ "files": (0..n).map(|i| json!({ "name": format!("{i}.csv"), "size": size })).collect::<Vec<_>>() });
    assert_eq!(a.send("POST", "/v1/imports", files(11, 10)).await.status, 422);
    assert_eq!(a.send("POST", "/v1/imports", files(2, 3 * 1024 * 1024)).await.status, 422);
    let cookies = a.cookies.clone();
    let tries = |path: &'static str, body: Value| {
        let tries: Vec<_> = (0..14)
            .map(|_| {
                let mut v = Visitor::new(&demo, "192.0.2.1");
                v.cookies = cookies.clone();
                let body = body.clone();
                async move { v.send("POST", path, body).await.status.as_u16() }
            })
            .collect();
        join_all(tries.into_iter())
    };
    let done = tries("/v1/imports", files(1, 10)).await;
    // The one Tidewater came in with counts.
    assert_eq!((done.iter().filter(|s| **s == 201).count(), done.iter().filter(|s| **s == 409).count()), (9, 5), "{done:?}");
    let done = tries("/v1/exports", json!({})).await;
    assert_eq!(done.iter().filter(|s| **s < 300).count(), 10, "{done:?}");

    // Who somebody is can be changed to the invented staff and to nobody else.
    let staff = a.get("/v1/demo").await.body["staff"].clone();
    let names: Vec<&str> = staff.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Grace Lin", "Nora Whitfield", "Maya Lund", "Jo Ek", "Priya Santoro", "Ines Duarte"]);
    let place = a.place(&main).await;
    let omar: Uuid = sqlx::query_scalar("SELECT id FROM platform.staff_user WHERE name = 'Omar Dahl'").fetch_one(&place.pool).await.unwrap();
    for nobody in [json!("Omar Dahl"), json!(omar), json!("schedule-manager"), json!("Coach"), json!("")] {
        assert_eq!(a.send("POST", "/v1/demo/staff", json!({ "as": nobody })).await.status, 404, "{nobody}");
    }
    assert_eq!(a.get("/v1/imports").await.status, 200);
    assert_eq!(a.send("POST", "/v1/demo/staff", json!({ "as": "front-desk" })).await.status, 200);
    let session = a.get("/v1/session").await.body;
    assert_eq!(session["name"], "Jo Ek");
    assert!(session["permissions"]["people.read"].is_array(), "{session}");
    // A schedule opens where most is going on.
    let busiest = a.get("/v1/schedule/setup").await.body["busiest_club_id"].clone();
    let harbour: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater Harbour'").fetch_one(&place.pool).await.unwrap();
    assert_eq!(busiest, json!(harbour));
    // Only what the front desk does, and only at its clubs.
    assert_eq!(a.get("/v1/people").await.status, 200);
    assert_eq!(a.get("/v1/imports").await.status, 403);
    assert_eq!(a.get("/v1/staff").await.status, 403);
    assert_eq!(a.send("POST", "/v1/demo/staff", json!({ "as": "coach" })).await.status, 200);
    let day = a.get("/v1/my-day").await.body;
    assert!(!day["sessions"].as_array().unwrap().is_empty(), "{day}");
    assert_eq!(day["busy_days"].as_array().unwrap().len(), 7, "{day}");
    assert_eq!(a.get("/v1/people").await.status, 403);

    // Without a copy there is nothing to see but the page, and it says what it is.
    let mut nobody = Visitor::new(&demo, "192.0.2.9");
    for path in ["/v1/demo", "/v1/people", "/v1/exports/1"] {
        assert_eq!(nobody.get(path).await.status, 401, "{path}");
    }
    assert_eq!(nobody.get("/v1/nothing").await.status, 404);
    assert_eq!(nobody.get("/v1/health").await.status, 200);
    assert_eq!(&nobody.get("/v1/demo/old-system.zip").await.bytes[..2], b"PK");
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_connects_to_no_database_and_calls_no_address(pool: PgPool) {
    let main = App { reads_from: Some("192.0.2.10".into()), ..app(pool) };
    let small = Limits { ready: 1, ..limits() };
    keep(&main, &small, true).await.unwrap();
    let demo = Demo::new(main.clone(), small, 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    a.enter().await;
    let there = "/v1/feeds/old-system/connection";
    let typed = json!({ "engine": "postgres", "host": "localhost", "port": 5432, "database": "desk", "user": "reader", "password": Uuid::new_v4() });
    let acts = ["try", "keep", "read", "stop"].map(|act| ("POST", there, json!({ "do": act })));
    let rest = [("PUT", there, typed), ("DELETE", there, json!({})), ("PUT", "/v1/connections/address", json!({ "on": true }))];
    for (method, path, body) in acts.into_iter().chain(rest) {
        let said = a.send(method, path, body.clone()).await;
        assert_eq!(said.status, 409, "{method} {path} {body}: {}", said.body);
        assert!(said.body.to_string().contains("The demo reads no other system."), "{}", said.body);
    }
    assert_eq!(a.get("/v1/connections/address").await.body, json!({ "can": false, "address": null, "changing": false, "problem": null }));

    // Not from its own clock either, whatever is written in its database.
    let place = a.place(&main).await;
    sqlx::raw_sql(
        "DELETE FROM platform.connection;
         INSERT INTO platform.feed (id, source, every_minutes, full_every_days, shrink_percent) VALUES (gen_random_uuid(), 'other-desk', 15, 1, 10);
         INSERT INTO platform.connection (id, feed_id, engine, host, port, database_name, user_name, recipe, keeps)
         SELECT gen_random_uuid(), id, 'postgres', 'localhost', 5432, 'desk', 'reader', 'version = 1', true FROM platform.feed WHERE source = 'other-desk'",
    )
    .execute(&place.pool)
    .await
    .unwrap();
    job(&demo, &place, Job::Follow).await;
    let asked: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.connection WHERE asked IS NOT NULL").fetch_one(&place.pool).await.unwrap();
    assert_eq!(asked, 0);
    for folder in ["reading/", "updates/requests/"] {
        assert_eq!(main.files.list(folder).await.unwrap(), Vec::<String>::new(), "{folder}");
        assert!(place.files.list(&format!("{folder}1")).await.is_err(), "a copy may not even look there: {folder}");
    }
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_reads_the_invented_app_and_no_other(pool: PgPool) {
    let other = harbor_core::connectors::PRETEND.replace("harbour-cloud", "other-cloud").replace("Harbour Cloud", "Other Cloud");
    harbor_core::connectors::add(Arc::new(harbor_core::connectors::Described::parse(&other).unwrap())).unwrap();
    let main = app(pool);
    let small = Limits { ready: 1, ..limits() };
    keep(&main, &small, true).await.unwrap();
    let demo = Demo::new(main.clone(), small, 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    a.enter().await;
    let listed = a.get("/v1/connectors").await.body;
    assert_eq!(listed.as_array().unwrap().iter().map(|c| c["code"].as_str().unwrap()).collect::<Vec<_>>(), ["harbour-cloud"]);

    let there = "/v1/feeds/harbour/app";
    let typed = |code: &str| json!({ "connector": code, "settings": { "account": "tidewater", "currency": "USD", "country": "US" }, "key": harbor::connectors::PRETEND_KEY });
    let said = a.send("PUT", there, typed("other-cloud")).await;
    assert!(said.status == 409 && said.body.to_string().contains("The demo reads no other system."), "{}", said.body);
    let said = a.send("PUT", there, typed("harbour-cloud")).await;
    assert_eq!(said.status, 200, "{}", said.body);
    let shown = a.get("/v1/connected-apps").await.body[0].clone();
    assert!(shown["found"]["files"].as_array().is_some_and(|f| !f.is_empty()) && shown["problem"].is_null(), "{shown}");

    // What it brings is taken by the regular work of that copy.
    let place = a.place(&main).await;
    let said = a.send("POST", there, json!({ "do": "keep" })).await;
    assert_eq!(said.status, 200, "{}", said.body);
    job(&demo, &place, Job::Follow).await;
    let came: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.import_batch WHERE source = 'harbour'").fetch_one(&place.pool).await.unwrap();
    assert_eq!(came, 1);

    // Not when its database says another one either, by hand or by the clock.
    sqlx::query("UPDATE platform.app_connection SET connector = 'other-cloud', keeps = true").execute(&place.pool).await.unwrap();
    for act in ["try", "keep", "read"] {
        assert_eq!(a.send("POST", there, json!({ "do": act })).await.status, 409, "{act}");
    }
    job(&demo, &place, Job::Follow).await;
    let asked: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.app_connection WHERE asked IS NOT NULL").fetch_one(&place.pool).await.unwrap();
    assert_eq!(asked, 0);
    let asked: Vec<String> = stored(&main).into_iter().filter(|f| f.starts_with("reading/")).collect();
    assert_eq!(asked, Vec::<String>::new());
    assert_eq!(a.send("DELETE", there, json!({})).await.status, 200);
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_made_up_address_gets_nobody_more_copies(pool: PgPool) {
    let main = app(pool);
    let small = Limits { ready: 3, from_one_address: 1, ..limits() };
    keep(&main, &small, true).await.unwrap();
    let demo = Demo::new(main.clone(), small, 2, 4);
    let mut states = Vec::new();
    let key = Uuid::now_v7().to_string();
    // What the edge writes, and what the visitor sends beside it.
    for (saw, sent) in [("192.0.2.1", "192.0.2.1"), ("192.0.2.1", "10.0.0.1"), ("192.0.2.1", "192.0.2.2, 10.0.0.2"), ("192.0.2.2", "192.0.2.1")] {
        let mut r = Request::post("/v1/demo")
            .header("x-harbor-request", "1")
            .header("x-forwarded-for", sent)
            .header(EDGE_SAW, saw)
            .header(EDGE_RAN, &key)
            .body(Body::empty())
            .unwrap();
        let from = Address::from_the_edge(r.headers(), &key);
        r.extensions_mut().insert(from);
        states.push(front::router(demo.clone()).oneshot(r).await.unwrap().status().as_u16());
    }
    assert_eq!(states, [200, 429, 429, 200]);
}

/// Each role is a real session of one person, with the rights that person has anywhere.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_visitor_is_one_role_at_a_time_with_its_own_rights(pool: PgPool) {
    let main = app(pool);
    let small = Limits { ready: 1, ..limits() };
    keep(&main, &small, true).await.unwrap();
    let demo = Demo::new(main.clone(), small, 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    // A role nobody has takes no copy.
    assert_eq!(a.send("POST", "/v1/demo?as=owner", json!({})).await.status, 404);
    assert!(a.cookies.is_empty());
    // A link can name the role to begin with.
    assert_eq!(a.send("POST", "/v1/demo?as=coach", json!({})).await.status, 200);
    assert_eq!(a.get("/v1/session").await.body["name"], "Priya Santoro");
    let place = a.place(&main).await;
    let club = |name: &'static str| sqlx::query_scalar::<_, Uuid>("SELECT id FROM platform.club WHERE name = $1").bind(name);
    let harbour = club("Tidewater Harbour").fetch_one(&place.pool).await.unwrap();
    let foundry = club("Tidewater Foundry").fetch_one(&place.pool).await.unwrap();
    let classes = |c: Uuid| format!("/v1/schedule?club_id={c}&from=2030-01-07&to=2030-01-09");

    // Role, person, what they open, and what they are refused.
    let (here, there) = (classes(harbour), classes(foundry));
    let table: [(&str, &str, &[&str], &[&str]); 6] = [
        ("administrator", "Grace Lin", &["/v1/staff", "/v1/roles", "/v1/audit-log", "/v1/people", &here, &there], &[]),
        ("regional-manager", "Nora Whitfield", &["/v1/people", "/v1/audit-log", &here], &[&there, "/v1/imports", "/v1/keys"]),
        ("club-manager", "Maya Lund", &["/v1/people", "/v1/audit-log", &here], &[&there, "/v1/imports", "/v1/keys"]),
        ("front-desk", "Jo Ek", &["/v1/people", &here], &[&there, "/v1/audit-log", "/v1/staff"]),
        ("coach", "Priya Santoro", &["/v1/my-day"], &["/v1/people", "/v1/audit-log", "/v1/staff"]),
        ("billing", "Ines Duarte", &["/v1/people", "/v1/invoices", "/v1/audit-log"], &["/v1/staff", "/v1/imports", &here]),
    ];
    assert_eq!(table.map(|t| t.0).to_vec(), harbor::hosted::ROLES.iter().map(|r| r.0).collect::<Vec<_>>());
    for (role, name, opens, refused) in table {
        let mut before = Visitor::new(&demo, "192.0.2.1");
        before.cookies = a.cookies.clone();
        assert_eq!(a.send("POST", "/v1/demo/staff", json!({ "as": role })).await.status, 200, "{role}");
        assert_eq!(a.get("/v1/session").await.body["name"], name);
        // The session they had is over.
        assert_eq!(before.get("/v1/session").await.status, 401, "{role}");
        for path in opens {
            let r = a.get(path).await;
            assert_eq!(r.status, 200, "{role} {path}: {}", r.body);
        }
        for path in refused {
            let status = a.get(path).await.status.as_u16();
            assert!([403, 404].contains(&status), "{role} {path}: {status}");
        }
    }
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.staff_session WHERE ended_at IS NULL").fetch_one(&place.pool).await.unwrap();
    assert_eq!(open, 1);

    // What somebody does stands in the activity under their own name.
    assert_eq!(a.send("POST", "/v1/demo/staff", json!({ "as": "front-desk" })).await.status, 200);
    let new = a.send("POST", "/v1/people", json!({ "first_name": "Quillon", "last_name": "Zebedee", "home_club_id": harbour })).await;
    assert_eq!(new.status, 201, "{}", new.body);
    let by: String =
        sqlx::query_scalar("SELECT actor->>'name' FROM platform.audit_log WHERE action = 'person.created' ORDER BY occurred_at DESC, id DESC LIMIT 1")
            .fetch_one(&place.pool)
            .await
            .unwrap();
    assert_eq!(by, "Jo Ek");
    end(&main).await;
}

/// Every file in the store, by its key.
fn stored(main: &App) -> Vec<String> {
    let harbor::files::Files::Folder(top) = &main.files else { unreachable!() };
    let (mut folders, mut found) = (vec![top.clone()], vec![]);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { folders.push(path) } else { found.push(path.strip_prefix(top).unwrap().to_str().unwrap().into()) }
        }
    }
    found
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_real_money_moves_in_a_copy(pool: PgPool) {
    // As on AWS, where a question for a provider and a job both leave as files.
    let main = App { work: Work::Queue, ..app(pool) };
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let (of_a, of_b) = (a.place(&main).await, b.place(&main).await);
    let name = of_a.place.as_ref().unwrap().name.clone();
    let key = || vec![("idempotency-key".to_string(), Uuid::now_v7().to_string())];
    let count = async |app: &App, sql: &'static str| sqlx::query_scalar::<_, i64>(sql).fetch_one(&app.pool).await.unwrap();
    let payments = "SELECT count(*) FROM billing.payment";
    let before = count(&of_b, payments).await;

    // Everything a card can do, with the provider that only pretends.
    let (account, club): (Uuid, Uuid) = sqlx::query_as(
        "SELECT a.id, a.club_id FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL
         WHERE a.person_id IS NOT NULL AND m.kind = 'card' AND m.token_ref !~ '_(declined|stolen|silent|expired)' AND EXISTS (SELECT 1 FROM billing.run WHERE club_id = a.club_id AND started_at IS NOT NULL) ORDER BY a.id LIMIT 1",
    )
    .fetch_one(&of_a.pool)
    .await
    .unwrap();
    a.extra = key();
    let paid =
        a.send("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": 1234, "how": "stored", "more_than_owed": true, "again": true })).await;
    assert_eq!((paid.status.as_u16(), &paid.body["state"], &paid.body["taken_minor"]), (201, &json!("paid"), &json!(1234)), "{}", paid.body);
    let payment = id(&paid);
    a.extra = key();
    let back = a.send("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Paid twice at the desk", "amount_minor": 1000 })).await;
    assert_eq!((back.status.as_u16(), &back.body["refunds"][0]["state"]), (201, &json!("done")), "{}", back.body);
    a.extra = key();
    let card = a.send("POST", &format!("/v1/billing/accounts/{account}/methods"), json!({ "kind": "card" })).await;
    assert_eq!((card.status.as_u16(), &card.body["state"]), (201, &json!("ready")), "{}", card.body);
    assert_eq!(card.body["url"], format!("/billing/pretend/{}", id(&card)));
    a.extra = key();
    let card = a.send("POST", &format!("/v1/billing/setups/{}/pretend", id(&card)), json!({ "behaves": "good" })).await;
    assert_eq!((card.status.as_u16(), &card.body["state"]), (200, &json!("done")), "{}", card.body);

    // A billing run, by the worker.
    let (run, version): (Uuid, i32) =
        sqlx::query_as("SELECT id, version FROM billing.run WHERE club_id = $1 AND state = 'ready'").bind(club).fetch_one(&of_a.pool).await.unwrap();
    a.extra = key();
    a.extra.push(("if-match".into(), format!("\"{version}\"")));
    let started = a.send("POST", &format!("/v1/billing/runs/{run}"), json!({ "action": "start" })).await;
    assert_eq!((started.status.as_u16(), &started.body["state"]), (200, &json!("running")), "{}", started.body);
    a.extra.clear();
    job(&demo, &of_a, Job::Bill(run)).await;
    let charged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE i.run_id = $1 AND p.state = 'paid'")
            .bind(run)
            .fetch_one(&of_a.pool)
            .await
            .unwrap();
    assert!(charged > 0);
    assert_eq!(count(&of_a, "SELECT count(*) FROM billing.payment WHERE state = 'sent' OR provider <> 'demo'").await, 0);
    assert_eq!(count(&of_a, "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line").await, 0);

    // The provider's books are in the copy's own folder, and no question or event was written for anything outside.
    let files = stored(&main);
    assert!(files.contains(&format!("payments/demo/{name}/charges/{payment}.json")));
    // What its runs started is written down as in any install. It says nothing to anybody outside, and goes with the copy.
    let started = format!("moves/{name}/by-itself/{club}.json");
    assert!(files.contains(&started), "{files:?}");
    for file in files.iter().filter(|file| **file != started) {
        assert!(file.starts_with("hosted/") || file.starts_with(&format!("jobs/{name}/")) || file.starts_with(&format!("payments/demo/{name}/")), "{file}");
    }
    assert_eq!(count(&of_b, payments).await, before);

    // A real provider is not offered, not taken, and refused by the database of the copy.
    let settings = format!("/v1/clubs/{club}/billing");
    let read = a.get(&settings).await.body;
    let offered: Vec<_> = read["provider_kinds"].as_array().unwrap().iter().map(|k| k["code"].as_str().unwrap()).collect();
    assert_eq!(offered, ["demo"]);
    a.extra = key();
    let real = json!({ "provider": { "provider": "stripe", "key_name": "ours", "settings": {}, "on": true } });
    let refused = a.send("POST", &settings, real).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(refused.body["detail"].as_str().unwrap().contains("only the pretend provider"), "{}", refused.body);
    let stripe = Uuid::now_v7();
    let add = "INSERT INTO billing.provider_account (id, club_id, provider, key_name, settings, state) VALUES ($1, $2, 'stripe', 'ours', '{}', 'on')";
    let error = sqlx::query(add).bind(stripe).bind(club).execute(&of_a.pool).await.unwrap_err().to_string();
    assert!(error.contains("cannot be changed in the demo"), "{error}");

    // Even one that got past all of that is never asked.
    sqlx::query("ALTER TABLE billing.provider_account DISABLE TRIGGER closed_in_the_demo").execute(&of_a.pool).await.unwrap();
    sqlx::query(add).bind(stripe).bind(club).execute(&of_a.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET provider = 'stripe' WHERE account_id = $1 AND is_default").bind(account).execute(&of_a.pool).await.unwrap();
    a.extra = key();
    let missed =
        a.send("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": 1234, "how": "stored", "more_than_owed": true, "again": true })).await;
    assert_eq!((missed.status.as_u16(), &missed.body["state"], &missed.body["taken_minor"]), (201, &json!("missed"), &Value::Null), "{}", missed.body);
    assert!(missed.body["decline_text"].as_str().unwrap().contains("only the pretend provider"), "{}", missed.body);
    assert_eq!(stored(&main).len(), files.len());

    // A notice reaches the copy its sender is in, and nobody else's.
    let (pretend, signs_with): (Uuid, String) = sqlx::query_as("SELECT id, pretend_key FROM billing.provider_account WHERE club_id = $1 AND provider = 'demo'")
        .bind(club)
        .fetch_one(&of_a.pool)
        .await
        .unwrap();
    let notice = json!({ "id": "one", "kind": "other", "about": "other" }).to_string();
    let signed = vec![("x-demo-signature".to_string(), harbor::billing::provider::sign_demo_notice(&signs_with, notice.as_bytes()))];
    let mut stranger = Visitor::new(&demo, "192.0.2.3");
    stranger.extra = signed.clone();
    let path = format!("/v1/payments/notices/{pretend}");
    assert_eq!(stranger.send("POST", &path, serde_json::from_str(&notice).unwrap()).await.status, 401);
    a.extra = vec![("x-demo-signature".into(), "wrong".into())];
    assert_eq!(a.raw("POST", &path, "application/json", notice.clone().into_bytes()).await.status, 400);
    a.extra = signed;
    assert_eq!(a.raw("POST", &path, "application/json", notice.into_bytes()).await.status, 200);
    let notices = "SELECT count(*) FROM billing.provider_notice";
    assert_eq!((count(&of_a, notices).await - count(&of_b, notices).await, count(&of_b, payments).await), (2, before));

    // Files to compare a run with are as small and as few as imports.
    let compare = format!("/v1/billing/runs/{run}/comparisons");
    let file = |csv: String| json!({ "file_name": "old.csv", "csv": csv, "with_tax": true });
    a.extra = key();
    assert_eq!(a.send("POST", &compare, file("id,amount\n".repeat(600_000))).await.status, 422);
    for n in 0..11 {
        a.extra = key();
        let reply = a.send("POST", &compare, file("id,amount\n1,10.00\n".into())).await;
        assert_eq!(reply.status.as_u16(), if n < 10 { 201 } else { 409 }, "{n}: {}", reply.body);
    }

    // When the time is up the books go with everything else.
    sqlx::query("UPDATE platform.place SET ends_at = now() - interval '1 second' WHERE name = $1").bind(&name).execute(&main.pool).await.unwrap();
    keep(&main, &limits(), false).await.unwrap();
    assert!(!stored(&main).iter().any(|file| file.contains(&name)));
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn adyen_is_never_reached_from_a_copy(pool: PgPool) {
    let main = App { work: Work::Queue, ..app(pool) };
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    a.enter().await;
    let copy = a.place(&main).await;
    let key = || vec![("idempotency-key".to_string(), Uuid::now_v7().to_string())];
    // Somebody who owes money and has nothing on its way.
    let (payer, club): (Uuid, Uuid) = sqlx::query_as(
        "SELECT a.id, a.club_id FROM billing.account a JOIN platform.club c ON c.id = a.club_id
         WHERE a.person_id IS NOT NULL AND billing.overdue(a.id, (now() AT TIME ZONE c.time_zone)::date + 1)
             + coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'credit'), 0) > 0
           AND EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = a.id AND ended_at IS NULL)
           AND NOT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = a.id AND state IN ('sent', 'unknown', 'pending')) ORDER BY a.id LIMIT 1",
    )
    .fetch_one(&copy.pool)
    .await
    .unwrap();

    // No account with it can be saved, whatever keys it names, neither here nor past the program.
    a.extra = key();
    let real = json!({ "provider": { "provider": "adyen", "key_name": "ours", "settings": { "merchant_account": "TidewaterCards" }, "on": true } });
    let refused = a.send("POST", &format!("/v1/clubs/{club}/billing"), real).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    let adyen = Uuid::now_v7();
    let add = "INSERT INTO billing.provider_account (id, club_id, provider, key_name, settings) VALUES ($1, $2, 'adyen', 'ours', '{\"merchant_account\": \"TidewaterCards\"}')";
    let error = sqlx::query(add).bind(adyen).bind(club).execute(&copy.pool).await.unwrap_err().to_string();
    assert!(error.contains("cannot be changed in the demo"), "{error}");
    let saved: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.provider_account WHERE provider <> 'demo'").fetch_one(&copy.pool).await.unwrap();
    assert_eq!(saved, 0);

    // With one that got in all the same, each thing Harbor could ask it is refused before it leaves.
    sqlx::query("ALTER TABLE billing.provider_account DISABLE TRIGGER closed_in_the_demo").execute(&copy.pool).await.unwrap();
    sqlx::query(add).bind(adyen).bind(club).execute(&copy.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET provider = 'adyen', payer_ref = 'payer-' || id WHERE account_id IN (SELECT id FROM billing.account WHERE club_id = $1)")
        .bind(club)
        .execute(&copy.pool)
        .await
        .unwrap();
    let only = "only the pretend provider";
    let says = |v: &Value| v.as_str().is_some_and(|s| s.contains(only));

    let tried = a.send("POST", &format!("/v1/billing/provider-accounts/{adyen}/test"), json!({})).await;
    assert!(tried.status == 200 && tried.body["answer"] == "refused" && says(&tried.body["note"]), "{}", tried.body);

    a.extra = key();
    let looked = a.send("POST", &format!("/v1/clubs/{club}/proving"), json!({ "action": "start" })).await;
    assert_eq!(looked.status, 202, "{}", looked.body);
    let run: Uuid = sqlx::query_scalar("SELECT id FROM billing.proof_run WHERE state = 'running'").fetch_one(&copy.pool).await.unwrap();
    job(&demo, &copy, Job::Prove(run)).await;
    let (state, why): (String, Option<String>) =
        sqlx::query_as("SELECT state, failure FROM billing.proof_run WHERE id = $1").bind(run).fetch_one(&copy.pool).await.unwrap();
    assert!(state == "stopped" && why.as_deref().is_some_and(|w| w.contains(only)), "{state}: {why:?}");

    a.extra = key();
    let reader = json!({ "provider_account_id": adyen, "device": "V400m-100000001", "name": "Front desk" });
    let reader = a.send("POST", &format!("/v1/clubs/{club}/terminals"), reader).await;
    assert_eq!(reader.status, 201, "{}", reader.body);
    a.extra = key();
    let desk = json!({ "account_id": payer, "amount_minor": 100, "more_than_owed": true });
    let desk = a.send("POST", &format!("/v1/terminals/{}/payments", id(&reader)), desk).await;
    assert_eq!((desk.status.as_u16(), &desk.body["state"], &desk.body["taken_minor"]), (201, &json!("missed"), &Value::Null), "{}", desk.body);

    a.extra = key();
    let card = a.send("POST", &format!("/v1/billing/accounts/{payer}/methods"), json!({ "kind": "card" })).await;
    assert!(card.status == 201 && card.body["state"] == "failed" && card.body["url"].is_null(), "{}", card.body);

    // A link to pay is an address of Harbor itself, and no page of a provider opens from it.
    a.extra = key();
    let link = a.send("POST", &format!("/v1/billing/accounts/{payer}/pay-link"), json!({ "kind": "card" })).await;
    assert_eq!(link.status, 201, "{}", link.body);
    let (_, secret) = link.body["url"].as_str().unwrap().split_once("/pay#").unwrap();
    a.extra.clear();
    let page = a.send("POST", "/v1/method-links/open", json!({ "secret": secret })).await;
    assert!(page.status == 200 && page.body["state"] == "failed" && page.body["url"].is_null(), "{}", page.body);

    // Nobody can tell a copy that something was paid.
    let notice = json!({ "live": "true", "notificationItems": [] }).to_string();
    assert_eq!(a.raw("POST", &format!("/v1/payments/notices/{adyen}"), "application/json", notice.into_bytes()).await.status, 400);

    let taken: i64 =
        sqlx::query_scalar("SELECT count(*) FROM billing.payment WHERE provider = 'adyen' AND state <> 'missed'").fetch_one(&copy.pool).await.unwrap();
    assert_eq!(taken, 0);
    let left: Vec<String> = stored(&main).into_iter().filter(|f| f.starts_with("payments/") && !f.starts_with("payments/demo/")).collect();
    assert!(left.is_empty(), "{left:?}");
    end(&main).await;
}

/// Tables that say who comes in and what they may do.
const DOORS: [&str; 12] = [
    "role",
    "role_grant",
    "group_rule",
    "sign_in_provider",
    "sign_in_setting",
    "sign_in_link",
    "sign_in_attempt",
    "staff_identity",
    "staff_passkey",
    "api_key",
    // When somebody was last here is the one thing that changes.
    "(SELECT id, email, name, disabled_at, invited_to, asked, problem FROM platform.staff_user)",
    "(SELECT * FROM members.app)",
];

async fn doors(app: &App) -> Vec<Value> {
    let mut all = Vec::new();
    for table in DOORS {
        let from = if table.starts_with('(') { table.to_string() } else { format!("platform.{table}") };
        let sql = format!("SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text), '[]') FROM {from} t");
        all.push(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(&app.pool).await.unwrap());
    }
    all
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_comes_in_can_be_seen_and_never_changed(pool: PgPool) {
    let main = app(pool);
    if !doors_stay_as_they_are(&main).await {
        assert!(doors_stay_as_they_are(&main).await, "two days began within minutes");
    }
    end(&main).await;
}

/// False when the demo's day changed on the way, since whoever comes next then finds another one.
async fn doors_stay_as_they_are(main: &App) -> bool {
    let day = keep(main, &limits(), true).await.unwrap().day;
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let (of_a, of_b) = (a.place(main).await, b.place(main).await);
    let before = doors(&of_a).await;
    assert_eq!(doors(&of_b).await, before);
    let first = |at: usize| before[at][0]["id"].as_str().unwrap().to_string();
    let (role, key, staff) = (first(0), first(9), first(10));

    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut routes = Vec::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, about) in methods.as_object().unwrap() {
            routes.push((about["operationId"].as_str().unwrap(), method.to_uppercase(), path));
        }
    }
    let (mut read, mut refused) = (0, 0);
    let table = routes::all();
    // Every route about it there is, also those added later.
    for (name, asks, body) in &table {
        let asks = if let PersonOnly(inside) = asks { &**inside } else { asks };
        let (_, method, path) = routes.iter().find(|r| r.0 == *name).unwrap();
        // What a club decides about its billing, its move and its look asks for the same, and can be tried in a copy. So can a
        // new club, a set of clubs, card readers and the test of a connection. Websites are closed on every server. The address
        // databases are read from is refused in words of its own, which `a_copy_connects_to_no_database_and_calls_no_address` looks at.
        if !matches!(asks, May("staff.manage" | "settings.manage", _) | Both("staff.manage" | "settings.manage", _))
            || ["/v1/clubs/", "/v1/club-sets", "/v1/moves/", "/v1/terminals/", "/v1/billing/", "/v1/apps", "/v1/connections/", "/v1/members/"]
                .iter()
                .any(|of| path.starts_with(of))
            || *name == "addClub"
            || harbor::developer::open::is_closed(path)
        {
            continue;
        }
        // Things that are there, so that only the demo itself can be what refuses.
        let its = if path.starts_with("/v1/roles") {
            &role
        } else if path.starts_with("/v1/keys") {
            &key
        } else {
            &staff
        };
        let path = path.replace("{id}", its).replace("{rule}", NOBODY).replace("{passkey}", NOBODY);
        a.extra = vec![("if-match".into(), "\"1\"".into()), ("idempotency-key".into(), (*name).into())];
        let reply = a.send(method, &path, body.clone()).await;
        if method == "GET" {
            read += 1;
            // A demo is run by nobody else, so there is nobody to let in.
            assert_eq!(reply.status, if *name == "readHelp" { 404 } else { 200 }, "{name}: {}", reply.body);
        } else {
            refused += 1;
            assert_eq!(reply.status, 403, "{name}: {}", reply.body);
            assert!(reply.body["detail"].as_str().unwrap().contains("switched off in the demo"), "{name}: {}", reply.body);
        }
    }
    assert!(read >= 6 && refused >= 16, "{read} {refused}");
    a.extra.clear();

    // Past that refusal, the database of a copy says no as well.
    let sure: Vec<String> = vec!["people.read".into()];
    assert!(harbor::auth::create_key(&of_a.pool, "mine", &sure).await.is_err());
    assert!(harbor::auth::ensure_staff(&mut of_a.pool.acquire().await.unwrap(), "mine@example.com", "Mine").await.is_err());
    assert!(harbor::auth::sign_in_link(&of_a.pool, "grace.lin@tidewater.example.com", "Grace Lin").await.is_err());
    for sql in [
        "UPDATE platform.role SET permissions = '{}'",
        "DELETE FROM platform.role_grant",
        "UPDATE platform.staff_user SET disabled_at = now()",
        "UPDATE platform.sign_in_setting SET idle_minutes = 5",
        "UPDATE platform.api_key SET revoked_at = now()",
        "UPDATE members.app SET origins = ARRAY['https://www.example.com']",
        "DELETE FROM members.app",
        "INSERT INTO messages.adapter (id, name, kind, channel) VALUES (gen_random_uuid(), 'x', 'outbox', 'email')",
        "UPDATE messages.adapter SET switched_on = NOT switched_on",
        "UPDATE messages.setup SET address = 'https://elsewhere.example.com'",
    ] {
        let error = sqlx::query(sql).execute(&of_a.pool).await.unwrap_err().to_string();
        assert!(error.contains("cannot be changed in the demo"), "{sql}: {error}");
    }
    assert_eq!(doors(&of_a).await, before);
    assert_eq!(doors(&of_b).await, before);
    // Someone who has been here a while is not asked to prove who they are.
    sqlx::query("UPDATE platform.staff_session SET created_at = now() - interval '2 hours', last_seen_at = now() - interval '2 hours'")
        .execute(&of_a.pool)
        .await
        .unwrap();
    assert!(a.send("POST", "/v1/exports", json!({})).await.status.is_success());
    // Whoever comes next finds the same.
    if keep(main, &limits(), false).await.unwrap().day != day {
        return false;
    }
    let mut next = Visitor::new(&demo, "192.0.2.3");
    next.enter().await;
    assert_eq!(doors(&next.place(main).await).await, before);
    true
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_website_and_no_member_comes_into_a_copy(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    a.enter().await;
    let of_a = a.place(&main).await;
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club LIMIT 1").fetch_one(&of_a.pool).await.unwrap();
    let site = "http://127.0.0.1:4620";

    // Behind the door the key every copy shows works, so it is the door that refuses.
    demo::fill(&main, 12, false).await.unwrap();
    let own = Client::new(&main).with("x-harbor-key", harbor::developer::demo::KEY).with("origin", site);
    assert_eq!(own.get("/v1/public/clubs").await.status, 200);

    // From a club's own website there is no cookie. A visitor who tries it by hand has one.
    let elsewhere = Visitor::new(&demo, "192.0.2.2");
    for mut who in [a, elsewhere] {
        who.extra = vec![("x-harbor-key".into(), harbor::developer::demo::KEY.into()), ("origin".into(), site.into())];
        for (method, path) in &common::closed(club) {
            let reply = who.send(method, path, json!({ "email": "ada@example.com" })).await;
            assert_eq!(reply.status, 404, "{method} {path}: {}", reply.body);
            let nobodys = who.send(method, "/v1/nothing-here", json!({})).await;
            assert_eq!((nobodys.status, nobodys.body), (reply.status, reply.body), "{method} {path}");
            assert!(!["access-control-allow-origin", "allow"].iter().any(|h| reply.headers.contains_key(*h)), "{method} {path}");
        }
        assert_eq!(who.get("/v1/reference").await.status, 200);
    }
    let left: i64 =
        sqlx::query_scalar("SELECT (SELECT count(*) FROM members.attempt) + (SELECT count(*) FROM members.session)").fetch_one(&of_a.pool).await.unwrap();
    assert_eq!(left, 0);
    // Past the door, the database says no and a code has no way out.
    let one = sqlx::query(
        "INSERT INTO members.app (id, name, key, origins, redirects, scopes, made_by) SELECT gen_random_uuid(), 'x', 'hbp_x', origins, redirects, scopes, made_by FROM members.app",
    );
    assert!(one.execute(&of_a.pool).await.unwrap_err().to_string().contains("cannot be changed in the demo"));
    let code = harbor::developer::mail::Code {
        attempt: Uuid::now_v7(),
        email: "ada@example.com".into(),
        person: None,
        app: "Tidewater".into(),
        code: "ABCD2345".into(),
        other_phone: None,
    };
    assert!(harbor::developer::mail::send_code(&of_a, &code).await.is_err());
    end(&main).await;
}

async fn count(app: &App, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"))).fetch_one(&app.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_desk_does_stays_in_the_copy(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let (of_a, of_b) = (a.place(&main).await, b.place(&main).await);
    let name = of_a.place.as_ref().unwrap().name.clone();
    const TOUCHED: [&str; 6] = ["access.entry", "desk.sale", "desk.stock_movement", "billing.ledger_entry", "documents.document", "documents.sign_link"];
    let mut before = Vec::new();
    for table in TOUCHED {
        before.push(count(&of_b, table).await);
        assert_eq!(count(&of_a, table).await, before[before.len() - 1], "{table}");
    }

    // Nobody runs the invented machines. Those that worked still do hours later, and the one that was quiet stays quiet.
    let quiet = "SELECT array_agg(name ORDER BY name) FROM access.machine WHERE key_hash IS NOT NULL AND last_seen_at < now() - interval '5 minutes'";
    sqlx::query("UPDATE access.machine SET last_seen_at = last_seen_at - interval '2 hours'").execute(&of_a.pool).await.unwrap();
    let some: Uuid = sqlx::query_scalar("SELECT club_id FROM access.machine WHERE key_hash IS NOT NULL LIMIT 1").fetch_one(&of_a.pool).await.unwrap();
    let all: Vec<String> = sqlx::query_scalar(quiet).fetch_one(&of_a.pool).await.unwrap();
    assert!(all.len() > 3, "{all:?}");
    assert_eq!(a.get(&format!("/v1/desk/floor?club_id={some}")).await.status, 200);
    let still: Vec<String> = sqlx::query_scalar(quiet).fetch_one(&of_a.pool).await.unwrap();
    assert_eq!(still, ["Pool door controller"]);

    // The door.
    let (point, club): (Uuid, Uuid) = sqlx::query_as(
        "SELECT p.id, p.club_id FROM access.point p JOIN platform.club c ON c.id = p.club_id WHERE p.kind = 'desk' AND c.name = 'Tidewater Harbour'",
    )
    .fetch_one(&of_a.pool)
    .await
    .unwrap();
    let person: Uuid =
        sqlx::query_scalar("SELECT id FROM people.person WHERE home_club_id = $1 ORDER BY id LIMIT 1").bind(club).fetch_one(&of_a.pool).await.unwrap();
    let entry = json!({ "club_id": club, "point_id": point, "person_id": person, "let_in": false, "note": "Forgot their shoes" });
    let entry = a.send("POST", "/v1/desk/entries", entry).await;
    assert_eq!(entry.status, 201, "{}", entry.body);
    assert_eq!(b.send("POST", &format!("/v1/desk/entries/{}/undo", id(&entry)), json!({})).await.status, 404);

    // The till.
    let water: Uuid = sqlx::query_scalar("SELECT id FROM desk.item WHERE name = 'Water, half litre'").fetch_one(&of_a.pool).await.unwrap();
    let lines = json!([{ "item_id": water, "quantity": 2, "unit_minor": 250 }]);
    let sale = json!({ "club_id": club, "point_id": point, "lines": lines, "payments": [{ "method": "cash", "amount_minor": 500 }] });
    a.extra = vec![("idempotency-key".into(), "two waters".into())];
    let sale = a.send("POST", "/v1/desk/sales", sale).await;
    a.extra.clear();
    assert_eq!(sale.status, 201, "{}", sale.body);
    let sale = format!("/v1/desk/sales/{}", id(&sale));
    assert_eq!((a.get(&sale).await.status.as_u16(), b.get(&sale).await.status.as_u16()), (200, 404));

    // A paper. Its link opens in the browser that has the copy, and nowhere else.
    let child: Uuid = sqlx::query_scalar(
        "SELECT p.id FROM people.person p JOIN people.relationship r ON r.to_person_id = p.id AND 'sign_for' = ANY(r.rights)
         WHERE p.birth_date > current_date - interval '17 years' AND NOT EXISTS (SELECT 1 FROM documents.document WHERE person_id = p.id) ORDER BY p.id LIMIT 1",
    )
    .fetch_one(&of_a.pool)
    .await
    .unwrap();
    let ask = |more: &str| json!({ "address": "https://demo.example.com", "club_id": club, more: true });
    let links = format!("/v1/people/{child}/sign-links");
    let link = a.send("POST", &links, ask("at_desk")).await;
    assert_eq!(link.status, 201, "{}", link.body);
    let secret = link.body["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    let holding = vec![("x-harbor-link".to_string(), secret.clone())];
    a.extra.clone_from(&holding);
    b.extra.clone_from(&holding);
    let mut elsewhere = Visitor::new(&demo, "192.0.2.3");
    elsewhere.extra = holding;
    assert_eq!((b.get("/v1/sign").await.status.as_u16(), elsewhere.get("/v1/sign").await.status.as_u16()), (401, 401));
    assert_eq!(Client::new(&main).with("x-harbor-link", &secret).get("/v1/sign").await.status, 401);
    let page = a.get("/v1/sign").await.body;
    let agreed = a.send("POST", "/v1/sign/electronic", json!({ "agreed": true, "text": page["electronic"] })).await;
    assert_eq!(agreed.status, 200, "{}", agreed.body);
    let paper = page["papers"].as_array().unwrap().iter().find(|p| p["person_id"] == json!(child)).unwrap();
    let mut signature = json!({ "name": page["signer"], "agreed": true, "may_sign": true, "answers": { "swims": "One length", "photos": false } });
    for key in ["person_id", "template_version_id", "text_sha256"] {
        signature[key] = paper[key].clone();
    }
    let signed = a.send("POST", "/v1/sign", signature).await;
    assert_eq!(signed.status, 200, "{}", signed.body);
    a.extra.clear();
    b.extra.clear();
    let document: Uuid = sqlx::query_scalar("SELECT id FROM documents.document WHERE person_id = $1").bind(child).fetch_one(&of_a.pool).await.unwrap();
    let file = format!("/v1/documents/{document}/file");
    assert!(a.get(&file).await.bytes.starts_with(b"%PDF"));
    assert_eq!(b.get(&file).await.status, 404);
    // Not among the papers that are locked for years.
    assert!(main.files.get(&format!("documents/{name}/signed/{document}.pdf")).await.unwrap().is_some());
    assert_eq!(main.files.get(&format!("documents/signed/{document}.pdf")).await.unwrap(), None);
    // The invented papers open in every copy, though no copy holds their files.
    let old: Uuid =
        sqlx::query_scalar("SELECT id FROM documents.document WHERE id <> $1 ORDER BY id LIMIT 1").bind(document).fetch_one(&of_a.pool).await.unwrap();
    for visitor in [&mut a, &mut b] {
        let reply = visitor.get(&format!("/v1/documents/{old}/file")).await;
        assert!(reply.status == 200 && reply.bytes.starts_with(b"%PDF"), "{}", reply.body);
    }

    // No pictures or papers of a visitor's own.
    let png = b"\x89PNG mine".to_vec();
    for (method, path) in [("PUT", format!("/v1/people/{person}/photo")), ("POST", format!("/v1/people/{person}/attachments?name=mine.png"))] {
        let reply = a.raw(method, &path, "application/octet-stream", png.clone()).await;
        assert!(reply.status == 409 && reply.body["detail"].as_str().unwrap().contains("takes no photos or papers"), "{path}: {}", reply.body);
    }
    assert_eq!(count(&of_a, "documents.attachment").await, 0);
    let own: i64 = sqlx::query_scalar("SELECT count(*) FROM people.person_photo WHERE object_key NOT LIKE 'demo/faces/%'").fetch_one(&of_a.pool).await.unwrap();
    assert_eq!(own, 0);

    for (table, was) in TOUCHED.iter().zip(before) {
        assert!(count(&of_a, table).await > was, "{table}");
        assert_eq!(count(&of_b, table).await, was, "{table}");
    }
    end(&main).await;
}

/// Who was let in and who was refused at a club in the half hour before a moment, and how many entries lie after it.
async fn just_before(db: &PgPool, club: Uuid, at: DateTime<Utc>) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE let_in AND happened_at BETWEEN $2 - interval '30 minutes' AND $2), count(*) FILTER (WHERE NOT let_in AND happened_at BETWEEN $2 - interval '30 minutes' AND $2),
           count(*) FILTER (WHERE happened_at > $2) FROM access.entry WHERE club_id = $1",
    )
    .bind(club)
    .bind(at)
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_opens_a_copy_finds_people_at_the_desk_at_any_hour(pool: PgPool) {
    let main = app(pool);
    let one = Limits { ready: 1, ..limits() };
    keep(&main, &one, true).await.unwrap();
    // This copy was made hours ago, and nobody came in since.
    let name: String = sqlx::query_scalar("SELECT name FROM platform.place WHERE state = 'spare'").fetch_one(&main.pool).await.unwrap();
    let copy = PgPool::connect_with(main.pool.connect_options().as_ref().clone().database(&name)).await.unwrap();
    sqlx::query("ALTER TABLE access.entry DISABLE TRIGGER USER").execute(&copy).await.unwrap();
    sqlx::query("UPDATE access.entry SET happened_at = happened_at - interval '30 hours'").execute(&copy).await.unwrap();
    sqlx::query("ALTER TABLE access.entry ENABLE TRIGGER USER").execute(&copy).await.unwrap();
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater Harbour'").fetch_one(&copy).await.unwrap();
    assert_eq!(just_before(&copy, club, Utc::now()).await, (0, 0, 0));

    let demo = Demo::new(main.clone(), one, 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    a.enter().await;
    let (came, refused, ahead) = just_before(&copy, club, Utc::now()).await;
    assert!(came >= 5 && refused >= 1 && ahead == 0, "{came} came in, {refused} did not, {ahead} are ahead of the clock");
    let floor = a.get(&format!("/v1/desk/floor?club_id={club}")).await;
    assert_eq!(floor.status, 200, "{}", floor.body);
    assert!(floor.body["waiting"].as_array().unwrap().iter().any(|w| w["reason"] == "frozen"), "{}", floor.body["waiting"]);

    // Three in the morning at the club, when nobody of the invented day comes.
    let night: DateTime<Utc> = sqlx::query_scalar("SELECT ((now() AT TIME ZONE 'America/New_York')::date + 2 + time '03:00') AT TIME ZONE 'America/New_York'")
        .fetch_one(&copy)
        .await
        .unwrap();
    assert_eq!(just_before(&copy, club, night).await, (0, 0, 0));
    demo_desk::up_to_now(&copy, night).await.unwrap();
    assert_eq!(just_before(&copy, club, night).await, (5, 1, 0));
    demo_desk::up_to_now(&copy, night).await.unwrap();
    assert_eq!(just_before(&copy, club, night).await, (5, 1, 0), "nobody comes twice");

    // Whatever the hour, somebody whose plan really is frozen was refused, also right after the invented day refused another.
    for minutes in (0..24 * 60).step_by(20) {
        let at = night + chrono::Duration::minutes(24 * 60 + minutes);
        demo_desk::up_to_now(&copy, at).await.unwrap();
        let frozen: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM access.entry e WHERE e.club_id = $1 AND NOT e.let_in AND e.happened_at BETWEEN $2 - interval '30 minutes' AND $2
               AND (SELECT bool_and(m.state = 'frozen') FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
                 WHERE mp.person_id = e.person_id AND mp.ends_on IS NULL AND m.state IN ('active', 'frozen')))",
        )
        .bind(club)
        .bind(at)
        .fetch_one(&copy)
        .await
        .unwrap();
        assert!(frozen, "{at}");
    }
    copy.close().await;
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_sends_no_mail_and_calls_no_webhook(pool: PgPool) {
    ALLOW_PRIVATE.store(true, Ordering::SeqCst);
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let mut a = Visitor::new(&demo, "192.0.2.1");
    a.enter().await;
    let of_a = a.place(&main).await;
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater Harbour'").fetch_one(&of_a.pool).await.unwrap();

    // Another program, waiting to be called.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let hook = a.send("POST", "/v1/webhooks", json!({ "name": "Mine", "url": url, "events": [] })).await;
    assert_eq!(hook.status, 201, "{}", hook.body);
    let hook: Uuid = hook.body["endpoint"]["id"].as_str().unwrap().parse().unwrap();
    let child: Uuid =
        sqlx::query_scalar("SELECT to_person_id FROM people.relationship WHERE 'sign_for' = ANY(rights) LIMIT 1").fetch_one(&of_a.pool).await.unwrap();
    let old: Uuid = sqlx::query_scalar("SELECT id FROM platform.webhook_delivery LIMIT 1").fetch_one(&of_a.pool).await.unwrap();
    for (path, body) in [
        (format!("/v1/webhooks/{hook}/test"), json!({})),
        (format!("/v1/webhook-deliveries/{old}/resend"), json!({})),
        (format!("/v1/people/{child}/sign-links"), json!({ "address": "https://demo.example.com", "club_id": club, "send": true })),
        ("/v1/message-kinds/membership_started/test".into(), json!({ "club_id": club, "language": "en" })),
    ] {
        let reply = a.send("POST", &path, body).await;
        assert!(reply.status == 409 && reply.body["detail"].as_str().unwrap().contains("Nothing is sent from the demo"), "{path}: {}", reply.body);
    }

    // Past those refusals, whatever is lined up stays where it is.
    let waiting = "INSERT INTO platform.webhook_delivery (id, endpoint_id, event_id, event_type, body) VALUES ($1, $2, $1, 'person.updated', '{}')";
    sqlx::query(waiting).bind(Uuid::now_v7()).bind(hook).execute(&of_a.pool).await.unwrap();
    let mail = async || {
        sqlx::query_scalar::<_, Uuid>("UPDATE messages.message SET state = 'waiting', due_at = now(), sent_at = NULL WHERE id = (SELECT id FROM messages.message WHERE state = 'sent' ORDER BY id LIMIT 1) RETURNING id")
            .fetch_one(&of_a.pool)
            .await
            .unwrap()
    };
    let message = mail().await;
    let adapter: Uuid = sqlx::query_scalar("SELECT id FROM messages.adapter").fetch_one(&of_a.pool).await.unwrap();
    for work in [Job::Route, Job::Send, Job::Remind, Job::Sender(adapter), Job::Word(Uuid::now_v7())] {
        job(&demo, &of_a, work).await;
    }
    let told: (String, String) = sqlx::query_as("SELECT state, why FROM messages.message WHERE id = $1").bind(message).fetch_one(&of_a.pool).await.unwrap();
    assert_eq!(told, ("would_send".into(), "Nothing is sent from the demo.".into()));
    let harbor::files::Files::Folder(folder) = &main.files else { unreachable!() };
    for kind in ["outbox", "outgoing", "sent", "events"] {
        assert!(!folder.join(kind).exists(), "{kind}");
        assert!(of_a.files.put(&format!("{kind}/1.json"), vec![]).await.is_err(), "{kind}");
    }
    // Nor when something asks the sender itself.
    let another = mail().await;
    harbor::routing::send(&of_a).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM messages.message WHERE id = $1").bind(another).fetch_one(&of_a.pool).await.unwrap();
    assert_eq!(state, "would_send");
    let tries: Vec<(String, i32)> =
        sqlx::query_as("SELECT state, tries FROM platform.webhook_delivery WHERE endpoint_id = $1").bind(hook).fetch_all(&of_a.pool).await.unwrap();
    assert!(!tries.is_empty() && tries.iter().all(|t| *t == ("waiting".into(), 0)), "{tries:?}");
    assert!(!folder.join("outgoing").exists() && !folder.join("outbox").exists());
    assert!(tokio::time::timeout(Duration::from_secs(1), listener.accept()).await.is_err(), "somebody called");

    // The same two do leave a Harbor that is no copy, so this would notice.
    sqlx::query("UPDATE platform.webhook_delivery SET state = 'waiting', due_at = now() WHERE endpoint_id = $1").bind(hook).execute(&of_a.pool).await.unwrap();
    let message = mail().await;
    let own = App { files: main.files.clone(), place: None, ..of_a.clone() };
    let called = tokio::spawn(async move { tokio::time::timeout(Duration::from_secs(20), listener.accept()).await.is_ok() });
    harbor::routing::send(&own).await.unwrap();
    assert!(called.await.unwrap());
    assert!(folder.join(format!("outbox/{message}.json")).exists());
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_in_a_copy_shows_the_message_that_would_go(pool: PgPool) {
    let main = app(pool);
    keep(&main, &limits(), true).await.unwrap();
    let demo = Demo::new(main.clone(), limits(), 2, 4);
    let (mut a, mut b) = (Visitor::new(&demo, "192.0.2.1"), Visitor::new(&demo, "192.0.2.2"));
    a.enter().await;
    b.enter().await;
    let of_a = a.place(&main).await;
    const NEW: &str = "SELECT count(*) FROM messages.message WHERE state = 'would_send'";
    let new = async || sqlx::query_scalar::<_, i64>(NEW).fetch_one(&of_a.pool).await.unwrap();
    // The invented past sets nothing off.
    of_a.publish().await;
    assert_eq!(new().await, 0);
    let hooks = count(&of_a, "platform.webhook_delivery").await;

    let free: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT s.id, p.id, p.email FROM bookings.session s
           JOIN LATERAL (SELECT w.id, c.value AS email FROM people.person w JOIN people.person_contact c ON c.person_id = w.id AND c.kind = 'email' AND c.is_primary AND c.ended_at IS NULL
             WHERE w.home_club_id = s.club_id AND w.birth_date < current_date - interval '20 years' AND NOT EXISTS (SELECT 1 FROM messages.address_stop t WHERE lower(t.address) = lower(c.value)) ORDER BY w.id LIMIT 3) p ON true
         WHERE s.state = 'published' AND s.offering_id IS NULL AND s.taken < s.capacity AND s.starts_at BETWEEN now() + interval '1 day' AND now() + interval '5 days' ORDER BY s.starts_at, s.id, p.id LIMIT 30",
    )
    .fetch_all(&of_a.pool)
    .await
    .unwrap();
    let mut booked = None;
    for (session, person, email) in free {
        let body = json!({ "session_id": session, "person_id": person, "reason": "They asked at the desk" });
        let reply = a.send("POST", "/v1/bookings", body).await;
        if reply.status == 201 {
            booked = Some((session, person, email));
            break;
        }
    }
    let (session, person, email) = booked.expect("somebody can book something");
    let class: String =
        sqlx::query_scalar("SELECT coalesce(s.title, a.name) FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id WHERE s.id = $1")
            .bind(session)
            .fetch_one(&of_a.pool)
            .await
            .unwrap();

    // To whom, and what it says.
    let find = format!("/v1/messages?person_id={person}&kind=booking_made&state=would_send");
    let page = a.get(&find).await;
    let all = page.body["messages"].as_array().unwrap();
    assert_eq!(all.len(), 1, "{}", page.body);
    assert_eq!((all[0]["address"].as_str(), all[0]["why"].as_str()), (Some(email.as_str()), Some("Nothing is sent from the demo.")));
    assert!(all[0]["body"].as_str().unwrap().contains(&class), "{}", all[0]["body"]);
    assert!(all[0]["sent_at"].is_null());
    assert_eq!(b.get(&find).await.body["messages"], json!([]));

    // Once, however often it is looked at, and never on its way.
    let shown = new().await;
    for _ in 0..2 {
        of_a.publish().await;
        job(&demo, &of_a, Job::Route).await;
        job(&demo, &of_a, Job::Send).await;
    }
    assert_eq!(new().await, shown);
    let (going,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM messages.message WHERE state IN ('waiting', 'kept', 'sending')").fetch_one(&of_a.pool).await.unwrap();
    assert_eq!(going, 0);
    // Also not when something asks the sender itself.
    harbor::routing::send(&of_a).await.unwrap();
    assert_eq!((new().await, count(&of_a, "platform.webhook_delivery").await), (shown, hooks));
    end(&main).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_real_club_is_never_run_as_a_demo(pool: PgPool) {
    let main = app(pool);
    let refused = async || {
        assert!(keep(&main, &limits(), true).await.unwrap_err().to_string().contains("will not run it as a demo"));
        let reply = Visitor::new(&Demo::new(main.clone(), limits(), 1, 1), "192.0.2.1").send("POST", "/v1/demo", json!({})).await;
        assert_eq!(reply.status, 409);
        let places: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.place").fetch_one(&main.pool).await.unwrap();
        assert_eq!(places, 0);
    };
    // One person typed in is enough.
    let client = with_key(&main, &["people.write"]).await;
    assert_eq!(client.send("POST", "/v1/people", Some(json!({ "first_name": "Ada", "last_name": "Moss" }))).await.status, 201);
    refused().await;
    // So is a club, also one that calls itself what the invented ones do.
    let mut mine = folder(&[]);
    mine.insert("clubs.csv".into(), b"id,name,time_zone,currency,country\nC1,Tidewater Harbour,America/New_York,USD,US\n".to_vec());
    run_folder(&main, &mine, "mine", false, &actor()).await.unwrap();
    refused().await;
}

/// Fills a demo, and says how many could be on a company's list.
async fn filled(main: &App, people: usize) -> i64 {
    demo::fill(main, people, false).await.unwrap();
    demo::only_invented(&main.pool).await.unwrap();
    let waiting: Vec<(String, Vec<String>)> = sqlx::query_as(
        "SELECT c.name, array_agg(e.name ORDER BY e.name) FILTER (WHERE e.person_id IS NULL) FROM people.company c JOIN people.company_employee e ON e.company_id = c.id GROUP BY c.id",
    )
    .fetch_all(&main.pool)
    .await
    .unwrap();
    assert_eq!(waiting.len(), 3);
    let mut names = WAITING.map(String::from);
    names.sort();
    for (company, on_the_list) in waiting {
        assert_eq!(on_the_list, names, "{company}");
    }
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings.session").fetch_one(&main.pool).await.unwrap();
    assert!(sessions > 100, "{sessions}");
    sqlx::query_scalar(
        "SELECT count(*) FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE p.name = 'All Clubs' AND m.state = 'active'",
    )
    .fetch_one(&main.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_small_demo_has_all_companies(pool: PgPool) {
    // Too few for three companies of nine.
    assert!(filled(&app(pool), limits().people).await < 27);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_demo_with_hardly_anyone_has_all_companies(pool: PgPool) {
    assert!(filled(&app(pool), 12).await < 9);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_install_that_is_no_demo_has_none_of_it(pool: PgPool) {
    let main = app(pool);
    demo::fill(&main, 60, false).await.unwrap();
    let client = Client::new(&main).with("x-harbor-request", "1");
    for (method, path) in [("POST", "/v1/demo"), ("GET", "/v1/demo"), ("POST", "/v1/demo/staff"), ("GET", "/v1/demo/old-system.zip")] {
        assert_eq!(client.send(method, path, Some(json!({ "as": "coach" }))).await.status, 404, "{method} {path}");
    }
    // A cookie of the demo opens nothing here, and signing in works as it always did.
    let visit = Client::new(&main).with("cookie", "harbor-visit=x");
    assert_eq!(visit.get("/v1/session").await.status, 401);
    let (link, _) = harbor::auth::sign_in_link(&main.pool, "ada@example.com", "Ada Moss").await.unwrap();
    assert_eq!(client.send("POST", "/v1/session", Some(json!({ "token": link }))).await.status, 204);
}
