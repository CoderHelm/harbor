//! A role over a region is the same role at each of its clubs, as they are at that moment, and nothing else.
#![allow(clippy::unwrap_used)]

mod common;
#[allow(dead_code)]
mod routes;

use std::collections::{BTreeMap, BTreeSet};

use common::{Browser, Client, Reply, app};
use harbor::app::App;
use harbor::auth::{self, Came};
use harbor::files::Files;
use routes::NOBODY;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Land {
    app: App,
    /// An administrator.
    ada: Browser,
    north: Uuid,
    south: Uuid,
    west: Uuid,
    /// Has North, and lies in the coast.
    east: Uuid,
    /// Has South itself.
    coast: Uuid,
    empty: Uuid,
}

impl Land {
    async fn new(pool: PgPool) -> Self {
        let app = app(pool);
        let ada = Browser::staff(&app, "ada@example.com", &[]).await;
        let [north, south, west] = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
        for (id, name) in [(north, "Tidewater North"), (south, "Tidewater South"), (west, "Tidewater West")] {
            sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, $2, 'America/New_York', 'USD', 'US')")
                .bind(id)
                .bind(name)
                .execute(&app.pool)
                .await
                .unwrap();
        }
        let mut land = Self { app, ada, north, south, west, east: north, coast: north, empty: north };
        land.coast = land.add("Coast", None).await;
        land.east = land.add("East", Some(land.coast)).await;
        land.empty = land.add("Nothing yet", None).await;
        land.set("Coast", land.coast, None, &[south]).await;
        land.set("East", land.east, Some(land.coast), &[north]).await;
        land
    }

    async fn add(&self, name: &str, inside: Option<Uuid>) -> Uuid {
        let r = self.ada.post("/v1/regions", json!({ "name": name, "inside": inside })).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body["id"].as_str().unwrap().parse().unwrap()
    }

    async fn version(&self, region: Uuid) -> i64 {
        let version: i32 = sqlx::query_scalar("SELECT version FROM platform.region WHERE id = $1").bind(region).fetch_one(&self.app.pool).await.unwrap();
        version.into()
    }

    async fn look(&self, who: &Browser, region: Uuid, terms: &Value) -> Reply {
        who.post(&format!("/v1/regions/{region}/look"), terms.clone()).await
    }

    async fn put(&self, who: &Browser, region: Uuid, mut terms: Value, seen: &Value) -> Reply {
        terms["seen"] = seen.clone();
        who.send("PUT", &format!("/v1/regions/{region}"), Some(self.version(region).await), Some(terms)).await
    }

    /// Looks at the change and makes it.
    async fn set(&self, name: &str, region: Uuid, inside: Option<Uuid>, clubs: &[Uuid]) -> Value {
        let terms = json!({ "name": name, "inside": inside, "clubs": clubs });
        let effect = self.look(&self.ada, region, &terms).await;
        assert_eq!(effect.status, 200, "{}", effect.body);
        let done = self.put(&self.ada, region, terms, &effect.body["seen"]).await;
        assert_eq!(done.status, 200, "{}", done.body);
        effect.body
    }

    async fn role(&self, name: &str) -> Uuid {
        sqlx::query_scalar("SELECT id FROM platform.role WHERE name = $1").bind(name).fetch_one(&self.app.pool).await.unwrap()
    }

    async fn make_role(&self, name: &str, permissions: &[&str]) -> Uuid {
        let r = self.ada.post("/v1/roles", json!({ "name": name, "permissions": permissions })).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body["id"].as_str().unwrap().parse().unwrap()
    }

    async fn find(&self, who: &Browser, email: &str) -> Value {
        let all = who.get("/v1/staff").await.body;
        all.as_array().unwrap().iter().find(|s| s["email"] == email).cloned().unwrap_or_default()
    }

    async fn give(&self, who: &Browser, email: &str, roles: Value) -> Reply {
        let them = self.find(&self.ada, email).await;
        let path = format!("/v1/staff/{}", them["id"].as_str().unwrap());
        who.send("PATCH", &path, them["version"].as_i64(), Some(json!({ "roles": roles }))).await
    }

    /// Somebody who signed in and has one role over these regions.
    async fn over(&self, email: &str, role: &str, regions: &[Uuid]) -> Browser {
        let them = Browser::staff(&self.app, email, &[]).await;
        let r = self.give(&self.ada, email, json!([{ "role_id": self.role(role).await, "clubs": [], "regions": regions }])).await;
        assert_eq!(r.status, 200, "{}", r.body);
        them
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.app.pool).await.unwrap()
    }

    /// The text of the emails left for somebody.
    fn mails(&self, to: &str) -> Vec<String> {
        let Files::Folder(folder) = &self.app.files else { panic!("not a folder") };
        let all = common::whole(&folder.join("mail/requests"));
        let read = all.iter().map(|f| serde_json::from_slice::<Value>(&std::fs::read(f).unwrap()).unwrap());
        read.filter(|m| m["to"] == to).map(|m| m["text"].as_str().unwrap().to_string()).collect()
    }
}

/// Where a person may do something, as their session says it.
async fn may(who: &Browser, permission: &str) -> Option<BTreeSet<Uuid>> {
    let session = who.get("/v1/session").await;
    assert_eq!(session.status, 200, "{}", session.body);
    session.body["permissions"].get(permission).map(|clubs| clubs.as_array().unwrap().iter().map(|c| c.as_str().unwrap().parse().unwrap()).collect())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn everything_that_asks_about_rights_gives_one_answer(pool: PgPool) {
    let l = Land::new(pool).await;
    l.over("coast@example.com", "Club manager", &[l.coast]).await;
    l.over("east@example.com", "Content approver", &[l.east]).await;
    l.over("empty@example.com", "Club manager", &[l.empty]).await;
    Browser::staff(&l.app, "named@example.com", &[("Club manager", Some(vec![l.north])), ("Finance", None)]).await;
    let both = Browser::staff(&l.app, "both@example.com", &[]).await;
    let desk = l.role("Front desk").await;
    let given = l.give(&l.ada, "both@example.com", json!([{ "role_id": desk, "clubs": [l.west], "regions": [l.east] }])).await;
    assert_eq!(given.status, 200, "{}", given.body);
    assert_eq!(may(&both, "desk.use").await, Some([l.north, l.west].into()));
    // One who has it only through a directory group.
    let (provider, identity) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains, checked_at, tried_at, on_at)
         VALUES ($1, 'okta', 'Okta', 'https://example.com', 'x', 'https://example.com', '{example.com}', now(), now(), now())",
    )
    .bind(provider)
    .execute(&l.app.pool)
    .await
    .unwrap();
    Browser::staff(&l.app, "group@example.com", &[]).await;
    sqlx::query(
        "INSERT INTO platform.staff_identity (id, staff_user_id, provider_id, issuer, subject, email, groups)
         SELECT $1, id, $2, 'https://example.com', 'g', email, '{managers}' FROM platform.staff_user WHERE email = 'group@example.com'",
    )
    .bind(identity)
    .bind(provider)
    .execute(&l.app.pool)
    .await
    .unwrap();
    let rule = json!({ "group_value": "managers", "role_id": l.role("Club manager").await, "clubs": [], "region_id": l.coast });
    let added = l.ada.post(&format!("/v1/sign-in/providers/{provider}/groups"), rule).await;
    assert_eq!(added.status, 201, "{}", added.body);

    let people: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, email FROM platform.staff_user").fetch_all(&l.app.pool).await.unwrap();
    let mut db = l.app.pool.acquire().await.unwrap();
    let mut held = BTreeMap::new();
    for (id, email) in &people {
        let (through, came) = if email == "group@example.com" { (Some(identity), Came::Directory) } else { (None, Came::Otherwise) };
        held.insert(email.clone(), auth::access_of(&mut db, *id, through, came).await.unwrap().list());
    }
    drop(db);
    assert_eq!(held["group@example.com"]["staff.manage"].as_ref().unwrap().len(), 2, "the group reaches the clubs of its region");
    for club in [l.north, l.south, l.west] {
        for permission in auth::PERMISSIONS {
            let may: BTreeSet<&str> = held
                .iter()
                .filter(|(_, list)| list.get(*permission).is_some_and(|c| c.as_ref().is_none_or(|c| c.contains(&club))))
                .map(|(e, _)| e.as_str())
                .collect();
            let listed = l.ada.get(&format!("/v1/staff/page?scope=club:{club}&where=can:any:{permission}&limit=200")).await;
            assert_eq!(listed.status, 200, "{}", listed.body);
            let listed: BTreeSet<&str> = listed.body["rows"].as_array().unwrap().iter().map(|r| r["email"].as_str().unwrap()).collect();
            assert_eq!(listed, may, "{permission} at {club}");
        }
    }
}

/// Every question about who holds what goes to one view. Beside it, only what gives and takes roles reads these tables.
#[test]
fn nothing_else_works_out_who_holds_a_role() {
    const GIVES: [&str; 9] = ["auth.rs", "staff.rs", "providers.rs", "regions.rs", "demo_staff.rs", "demo_large.sql", "grants.sql", "keeper.rs", "copies.rs"];
    let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap();
            let Ok(source) = std::fs::read_to_string(&path) else { continue };
            for table in ["platform.role_grant", "platform.role_over", "platform.group_rule", "platform.group_over"] {
                assert!(GIVES.contains(&name) || !source.contains(table), "{name} reads {table}. Read platform.staff_role, which knows regions and groups");
            }
        }
    }
}

/// An answer without its moments, which are never the same twice.
fn timeless(body: &Value) -> Value {
    match body {
        Value::String(text) if chrono::DateTime::parse_from_rfc3339(text).is_ok() => json!("then"),
        Value::Array(all) => all.iter().map(timeless).collect(),
        Value::Object(all) => all.iter().map(|(name, value)| (name.clone(), timeless(value))).collect(),
        other => other.clone(),
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_route_answers_as_if_the_clubs_were_named(pool: PgPool) {
    let l = Land::new(pool).await;
    l.make_role("All of it", auth::PERMISSIONS).await;
    let region = l.over("region@example.com", "All of it", &[l.east]).await;
    let named = Browser::staff(&l.app, "named@example.com", &[("All of it", Some(vec![l.north]))]).await;
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let (table, mut asked) = (routes::all(), 0);
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, about) in methods.as_object().unwrap() {
            let name = about["operationId"].as_str().unwrap();
            let Some((_, _, body)) = table.iter().find(|r| r.0 == name) else { continue };
            // These answer about the one who asks, or end their session.
            if ["readSession", "readProfile", "lockSession", "signOut", "endSession"].contains(&name) {
                continue;
            }
            for club in [l.north, l.south] {
                let club = club.to_string();
                let parts = path.split('/').map(|part| match part {
                    "{day}" => "2030-01-07",
                    "{width}" => "320",
                    "{id}" if path.starts_with("/v1/clubs/") => &club,
                    part if part.starts_with('{') => NOBODY,
                    part => part,
                });
                let filled = parts.collect::<Vec<_>>().join("/");
                // Only a club is swapped. Any other id stays one that nothing has.
                let swap = |text: &str| {
                    let text = text.replace(&format!("club_id\":\"{NOBODY}"), &format!("club_id\":\"{club}"));
                    text.replace(&format!("club_id={NOBODY}"), &format!("club_id={club}"))
                };
                let body: Value = serde_json::from_str(&swap(&body.to_string())).unwrap();
                let filled = body.as_str().map_or(filled.clone(), |q| format!("{filled}?{q}"));
                let ask = async |b: &Browser| b.send(&method.to_uppercase(), &filled, Some(1), (method != "get").then(|| body.clone())).await;
                let (a, b) = (ask(&region).await, ask(&named).await);
                asked += 1;
                let refused = |r: &Reply| [401, 403, 404].contains(&r.status.as_u16());
                assert_eq!(refused(&a), refused(&b), "{name} at {club}: {} {} and {} {}", a.status, a.body, b.status, b.body);
                if method == "get" {
                    assert_eq!((a.status, timeless(&a.body)), (b.status, timeless(&b.body)), "{name} at {club}");
                }
            }
        }
    }
    assert!(asked > 300, "{asked}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_moves_counts_from_the_next_request_on(pool: PgPool) {
    let l = Land::new(pool).await;
    let maya = l.over("maya@example.com", "Club manager", &[l.coast]).await;
    assert_eq!(may(&maya, "staff.manage").await, Some([l.north, l.south].into()));
    // The same session, asked again.
    let effect = l.set("East", l.east, Some(l.coast), &[]).await;
    assert_eq!(
        (effect["gains"].as_array().unwrap().len(), effect["loses"][0]["name"].as_str(), effect["loses"][0]["clubs"][0]["name"].as_str()),
        (0, Some("maya"), Some("Tidewater North"))
    );
    assert_eq!(may(&maya, "staff.manage").await, Some([l.south].into()));
    l.set("East", l.east, Some(l.coast), &[l.north, l.west]).await;
    assert_eq!(may(&maya, "staff.manage").await, Some([l.north, l.south, l.west].into()));
    // The region above loses the one inside it.
    l.set("East", l.east, None, &[l.north, l.west]).await;
    assert_eq!(may(&maya, "staff.manage").await, Some([l.south].into()));
    // A club is in one region at most, so it left the other.
    l.set("Coast", l.coast, None, &[l.south, l.west]).await;
    assert_eq!(may(&maya, "staff.manage").await, Some([l.south, l.west].into()));
    let regions = l.ada.get("/v1/regions").await.body;
    let east = regions.as_array().unwrap().iter().find(|r| r["name"] == "East").unwrap();
    assert_eq!(east["clubs"], json!([l.north]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_region_without_clubs_gives_nothing_and_hides_nobody(pool: PgPool) {
    let l = Land::new(pool).await;
    let maya = l.over("maya@example.com", "Club manager", &[l.empty]).await;
    let grace = Browser::staff(&l.app, "grace@example.com", &[("Club manager", Some(vec![l.north]))]).await;
    assert_eq!(may(&maya, "people.read").await, None);
    for path in ["/v1/people", "/v1/staff", "/v1/clubs", "/v1/regions"] {
        assert_eq!(maya.get(path).await.status, 403, "{path}");
    }
    // Somebody who waits for a role is looked after by every manager. Maya does not wait.
    assert_eq!(l.find(&l.ada, "maya@example.com").await["state"], "active");
    assert_eq!(l.find(&grace, "maya@example.com").await, Value::Null);
    let desk = json!([{ "role_id": l.role("Front desk").await, "clubs": [l.north], "regions": [] }]);
    assert_eq!(l.give(&grace, "maya@example.com", desk).await.status, 404);
    // Nobody but an administrator can give a role over it, since nobody else holds one there.
    Browser::staff(&l.app, "ben@example.com", &[]).await;
    let over = json!([{ "role_id": l.role("Front desk").await, "clubs": [], "regions": [l.empty] }]);
    assert_eq!(l.give(&grace, "ben@example.com", over.clone()).await.status, 403);
    assert_eq!(l.give(&l.ada, "ben@example.com", over).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_region_with_every_club_is_not_every_club(pool: PgPool) {
    let l = Land::new(pool).await;
    l.set("Coast", l.coast, None, &[l.south, l.west]).await;
    let maya = l.over("maya@example.com", "Administrator", &[l.coast]).await;
    assert_eq!(may(&maya, "settings.manage").await, Some([l.north, l.south, l.west].into()));
    for path in ["/v1/keys", "/v1/imports", "/v1/sign-in/providers"] {
        assert_eq!(maya.get(path).await.status, 403, "{path}");
    }
    assert_eq!(maya.post("/v1/regions", json!({ "name": "Mine" })).await.status, 403);
    assert_eq!(l.count("SELECT count(*) FROM platform.administrator").await, 1);
    // So the one with every club cannot be switched off.
    let ada = l.find(&l.ada, "ada@example.com").await;
    let path = format!("/v1/staff/{}", ada["id"].as_str().unwrap());
    let off = l.ada.send("PATCH", &path, ada["version"].as_i64(), Some(json!({ "roles": [] }))).await;
    assert_eq!(off.status, 409, "{}", off.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_gives_a_role_over_more_than_they_hold(pool: PgPool) {
    let l = Land::new(pool).await;
    let desk = l.role("Front desk").await;
    let over = |regions: &[Uuid]| json!([{ "role_id": desk, "clubs": [], "regions": regions }]);
    let maya = l.over("maya@example.com", "Club manager", &[l.east]).await;
    let nora = Browser::staff(&l.app, "nora@example.com", &[("Club manager", Some(vec![l.north, l.south]))]).await;
    Browser::staff(&l.app, "ben@example.com", &[]).await;
    assert_eq!(l.give(&maya, "ben@example.com", over(&[l.coast])).await.status, 403, "the coast has a club more");
    assert_eq!(l.give(&maya, "ben@example.com", over(&[l.east])).await.status, 200);
    // Holding it at each club of the region is enough, however it was given.
    assert_eq!(l.give(&nora, "ben@example.com", over(&[l.coast])).await.status, 200);
    // Ben now has a role at a club where Maya has none, so Maya can no longer change it.
    assert_eq!(l.give(&maya, "ben@example.com", json!([])).await.status, 403);

    // Nobody gives one to themselves. What they have stays theirs to send back.
    let manager = l.role("Club manager").await;
    let own = json!([{ "role_id": manager, "clubs": [], "regions": [l.east] }]);
    let more = json!([{ "role_id": manager, "clubs": [], "regions": [l.east] }, { "role_id": desk, "clubs": [], "regions": [l.east] }]);
    assert_eq!(l.give(&maya, "maya@example.com", own).await.status, 200);
    assert_eq!(l.give(&maya, "maya@example.com", more).await.status, 403);
    let admin = l.role("Administrator").await;
    let hers = json!([{ "role_id": admin, "clubs": null, "regions": [] }, { "role_id": desk, "clubs": [], "regions": [l.empty] }]);
    let refused = l.give(&l.ada, "ada@example.com", hers).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(refused.body["detail"].as_str().unwrap().contains("themselves"), "{}", refused.body);

    // Clubs that are left out mean every club, and that is never said together with a region.
    for clubs in [json!([{ "role_id": desk, "regions": [l.east] }]), json!([{ "role_id": desk, "clubs": null, "regions": [l.east] }])] {
        assert_eq!(l.give(&l.ada, "ben@example.com", clubs).await.status, 422);
    }
    // A program that does not know regions changes nothing for somebody who has one.
    let old = l.give(&l.ada, "ben@example.com", json!([{ "role_id": desk, "clubs": [l.north] }])).await;
    assert_eq!((old.status.as_u16(), old.body["detail"].as_str().unwrap().contains("Send `regions`")), (422, true), "{}", old.body);
    assert_eq!(l.give(&l.ada, "ben@example.com", over(&[NOBODY.parse().unwrap()])).await.status, 422);
    let invite = json!({ "name": "Eve", "email": "eve@example.com", "way": "link", "roles": over(&[l.coast]) });
    assert_eq!(maya.post("/v1/staff", invite.clone()).await.status, 403);
    assert_eq!(nora.post("/v1/staff", invite).await.status, 201);
}

/// Whoever changes a region decides who may do what at its clubs, and a program never does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_neither_changes_a_region_nor_gives_a_role_over_one(pool: PgPool) {
    let l = Land::new(pool).await;
    l.over("maya@example.com", "Club manager", &[l.east]).await;
    let (maya, desk) = (l.find(&l.ada, "maya@example.com").await, l.role("Front desk").await);
    let provider = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains) VALUES ($1, 'openid', 'Directory', 'https://id.example.com', 'harbor', 'https://harbor.example.com', '{example.com}')",
    )
    .bind(provider)
    .execute(&l.app.pool)
    .await
    .unwrap();
    let rights = async || -> Value {
        let sql = "SELECT jsonb_build_array((SELECT jsonb_agg(t ORDER BY t.id) FROM platform.region t), (SELECT jsonb_agg(t ORDER BY t.club_id) FROM platform.club_region t),
          (SELECT jsonb_agg(t ORDER BY t::text) FROM platform.role_over t), (SELECT count(*) FROM platform.role_grant), (SELECT count(*) FROM platform.group_over),
          (SELECT count(*) FROM platform.group_rule), (SELECT count(*) FROM platform.staff_user))";
        sqlx::query_scalar(sql).fetch_one(&l.app.pool).await.unwrap()
    };
    let before = rights().await;
    let terms = json!({ "name": "East", "inside": l.coast, "clubs": [l.north, l.west] });
    let roles = json!([{ "role_id": desk, "clubs": [], "regions": [l.coast] }]);
    let key = common::with_key(&l.app, auth::PERMISSIONS).await.with("if-match", "\"1\"");
    for (method, path, body) in [
        ("POST", "/v1/regions".to_string(), Some(json!({ "name": "New" }))),
        ("POST", format!("/v1/regions/{}/look", l.east), Some(terms.clone())),
        ("PUT", format!("/v1/regions/{}", l.east), Some(terms)),
        ("DELETE", format!("/v1/regions/{}", l.empty), None),
        ("PATCH", format!("/v1/staff/{}", maya["id"].as_str().unwrap()), Some(json!({ "roles": roles }))),
        ("POST", "/v1/staff".into(), Some(json!({ "name": "Eve", "email": "eve@example.com", "way": "link", "roles": roles }))),
        (
            "POST",
            format!("/v1/sign-in/providers/{provider}/groups"),
            Some(json!({ "group_value": "desk", "role_id": desk, "clubs": [], "region_id": l.coast })),
        ),
    ] {
        let r = key.send(method, &path, body).await;
        assert_eq!(
            (r.status.as_u16(), &r.body["detail"]),
            (403, &json!("Only a person who signed in can do this. A key cannot.")),
            "{method} {path}: {}",
            r.body
        );
    }
    assert_eq!(rights().await, before);
}

/// A key is made for clubs by name. Its maker gives no more than the clubs their region has at that moment, and a club that
/// comes into the region later is theirs and not the key's.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_keeps_its_clubs_when_a_region_grows(pool: PgPool) {
    let l = Land::new(pool).await;
    let settings = l.make_role("Settings", &["settings.manage"]).await;
    let reader = l.make_role("Reader", &["content.read"]).await;
    let maya = Browser::staff(&l.app, "maya@example.com", &[]).await;
    let both = json!([{ "role_id": settings, "clubs": null, "regions": [] }, { "role_id": reader, "clubs": [], "regions": [l.coast] }]);
    let given = l.give(&l.ada, "maya@example.com", both).await;
    assert_eq!(given.status, 200, "{}", given.body);
    let make = async |clubs: Value| maya.post("/v1/keys", json!({ "name": "Website", "permissions": ["content.read"], "clubs": clubs })).await;
    for more in [json!([l.west]), json!([l.south, l.west]), json!(null)] {
        let r = make(more.clone()).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("forbidden")), "{more}: {}", r.body);
    }
    let made = make(json!([l.north, l.south])).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let program = Client::new(&l.app).with("x-api-key", made.body["key"].as_str().unwrap());
    let coast = async || {
        let all = program.get("/v1/regions").await.body;
        let coast = all.as_array().unwrap().iter().find(|r| r["name"] == "Coast").unwrap().clone();
        (coast["club_count"].clone(), coast["whole"].clone())
    };
    assert_eq!(coast().await, (json!(2), json!(true)));
    l.set("Coast", l.coast, None, &[l.south, l.west]).await;
    assert_eq!(coast().await, (json!(2), json!(false)), "the key sees no more than before");
    assert_eq!(may(&maya, "content.read").await, Some([l.north, l.south, l.west].into()));
    assert_eq!(make(json!([l.west])).await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn clubs_are_moved_only_by_somebody_who_could_give_the_roles(pool: PgPool) {
    let l = Land::new(pool).await;
    l.make_role("Settings only", &["settings.manage", "people.read"]).await;
    l.make_role("Staff only", &["staff.manage", "people.read"]).await;
    l.make_role("Both", &["settings.manage", "staff.manage", "people.read"]).await;
    l.over("maya@example.com", "Club manager", &[l.east]).await;
    let terms = json!({ "name": "East", "inside": l.coast, "clubs": [l.north, l.west] });
    let seen = l.look(&l.ada, l.east, &terms).await.body["seen"].clone();
    for role in ["Settings only", "Staff only", "Both"] {
        let who = Browser::staff(&l.app, &format!("{}@example.com", role.replace(' ', "-").to_lowercase()), &[(role, None)]).await;
        // The third may move clubs, and not hand out what a club manager can do.
        assert_eq!(l.look(&who, l.east, &terms).await.status, 403, "{role}");
        assert_eq!(l.put(&who, l.east, terms.clone(), &seen).await.status, 403, "{role}");
    }
    let key = common::with_key(&l.app, auth::PERMISSIONS).await.with("if-match", &format!("\"{}\"", l.version(l.east).await));
    let mut with_seen = terms.clone();
    with_seen["seen"] = seen.clone();
    assert_eq!(key.send("PUT", &format!("/v1/regions/{}", l.east), Some(with_seen)).await.status, 403);
    // Not without having looked, nor after somebody else came to it since.
    let blind = l.put(&l.ada, l.east, terms.clone(), &Value::Null).await;
    assert_eq!((blind.status.as_u16(), &blind.body["type"]), (409, &json!("look_first")));
    l.over("omar@example.com", "Front desk", &[l.east]).await;
    assert_eq!(l.put(&l.ada, l.east, terms.clone(), &seen).await.status, 409);
    // Not with a sign in from an hour ago.
    let seen = l.look(&l.ada, l.east, &terms).await.body["seen"].clone();
    let aged = "UPDATE platform.staff_session SET proved_at = proved_at - interval '1 hour'";
    sqlx::query(aged).execute(&l.app.pool).await.unwrap();
    let late = l.put(&l.ada, l.east, terms.clone(), &seen).await;
    assert_eq!((late.status.as_u16(), &late.body["type"]), (403, &json!("prove_again")));
    assert_eq!(l.count("SELECT count(*) FROM platform.club_region").await, 2, "nothing was moved");
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&l.app.pool).await.unwrap();
    assert_eq!(l.put(&l.ada, l.east, terms, &seen).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn regions_hold_together_when_two_change_at_once(pool: PgPool) {
    let l = Land::new(pool).await;
    // Each of the two puts itself into the other.
    let (a, b) = (l.add("One", None).await, l.add("Two", None).await);
    let (into_b, into_a) = (json!({ "name": "One", "inside": b, "clubs": [] }), json!({ "name": "Two", "inside": a, "clubs": [] }));
    let (x, y) = tokio::join!(l.put(&l.ada, a, into_b, &Value::Null), l.put(&l.ada, b, into_a, &Value::Null));
    let mut statuses = [x.status.as_u16(), y.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 422], "{} {}", x.body, y.body);
    // Four deep, and no deeper.
    let mut above = l.coast;
    for name in ["Second", "Third", "Fourth"] {
        above = l.add(name, Some(above)).await;
    }
    assert_eq!(l.ada.post("/v1/regions", json!({ "name": "Fifth", "inside": above })).await.status, 422);

    // A club comes in while the role is being given. The one who gives it does not hold it there.
    let maya = l.over("maya@example.com", "Club manager", &[l.east]).await;
    let nora = Browser::staff(&l.app, "nora@example.com", &[("Club manager", Some(vec![l.north]))]).await;
    Browser::staff(&l.app, "ben@example.com", &[]).await;
    let mut moving = l.app.pool.begin().await.unwrap();
    auth::hold_regions(&mut moving, true).await.unwrap();
    sqlx::query("INSERT INTO platform.club_region VALUES ($1, $2)").bind(l.west).bind(l.east).execute(&mut *moving).await.unwrap();
    let over = json!([{ "role_id": l.role("Front desk").await, "clubs": [], "regions": [l.east] }]);
    let give = l.give(&nora, "ben@example.com", over.clone());
    let done = async {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        moving.commit().await.unwrap();
    };
    let (given, ()) = tokio::join!(give, done);
    assert_eq!(given.status, 403, "{}", given.body);
    // Whoever has it over the region has it at the new club as well.
    assert_eq!(l.give(&maya, "ben@example.com", over).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_gains_and_who_loses_is_shown_kept_and_told(pool: PgPool) {
    let l = Land::new(pool).await;
    l.over("maya@example.com", "Club manager", &[l.east]).await;
    l.over("omar@example.com", "Front desk", &[l.east]).await;
    l.over("ines@example.com", "Club manager", &[l.coast]).await;
    // Has the same role at that club by name, so nothing changes for them there.
    Browser::staff(&l.app, "nora@example.com", &[]).await;
    let nora = json!([{ "role_id": l.role("Front desk").await, "clubs": [l.west], "regions": [l.east] }]);
    assert_eq!(l.give(&l.ada, "nora@example.com", nora).await.status, 200);
    // Cannot sign in, so they gain nothing yet and are not told.
    l.over("left@example.com", "Club manager", &[l.east]).await;
    sqlx::query("UPDATE platform.staff_user SET disabled_at = now() WHERE email = 'left@example.com'").execute(&l.app.pool).await.unwrap();

    // The same clubs again: nobody gains, so nobody is told.
    l.set("East Coast", l.east, Some(l.coast), &[l.north]).await;
    assert!(["maya", "ines", "ada"].iter().all(|n| l.mails(&format!("{n}@example.com")).is_empty()));

    let terms = json!({ "name": "East", "inside": l.coast, "clubs": [l.west] });
    let effect = l.look(&l.ada, l.east, &terms).await.body;
    let told = |list: &str| -> BTreeSet<(String, String, String, bool)> {
        let text = |v: &Value| v.as_str().unwrap().to_string();
        effect[list].as_array().unwrap().iter().map(|r| (text(&r["name"]), text(&r["role"]), text(&r["clubs"][0]["name"]), r["off"] == true)).collect()
    };
    let line = |name: &str, role: &str, club: &str, off: bool| (name.to_string(), role.to_string(), format!("Tidewater {club}"), off);
    let holders = |club: &str| {
        BTreeSet::from([
            line("maya", "Club manager", club, false),
            line("omar", "Front desk", club, false),
            line("ines", "Club manager", club, false),
            line("left", "Club manager", club, true),
        ])
    };
    assert_eq!(told("gains"), holders("West"));
    let mut lost = holders("North");
    lost.insert(line("nora", "Front desk", "North", false));
    assert_eq!(told("loses"), lost);
    // Looking changed nothing and told nobody.
    assert_eq!(l.count("SELECT count(*) FROM platform.audit_log WHERE action LIKE 'staff.%_clubs'").await, 0);

    assert_eq!(l.put(&l.ada, l.east, terms, &effect["seen"]).await.status, 200);
    let kept: Vec<(String, String, Value)> = sqlx::query_as(
        "SELECT u.name, a.action, coalesce(a.after, a.before) FROM platform.audit_log a JOIN platform.staff_user u ON u.id = a.subject_id WHERE a.action LIKE 'staff.%_clubs'",
    )
    .fetch_all(&l.app.pool)
    .await
    .unwrap();
    assert_eq!(kept.len(), effect["gains"].as_array().unwrap().len() + effect["loses"].as_array().unwrap().len());
    assert!(
        kept.iter().any(|(who, action, what)| who == "maya"
            && action == "staff.gained_clubs"
            && what["clubs"] == json!(["Tidewater West"])
            && what["region"] == "East")
    );
    assert_eq!(l.count("SELECT count(*) FROM platform.audit_log WHERE action = 'region.changed' AND after->'clubs' = '[\"Tidewater West\"]'").await, 1);
    // One email to each who looks after staff there, and none to whoever did it, the front desk or somebody who is off.
    for name in ["maya", "ines"] {
        let mails = l.mails(&format!("{name}@example.com"));
        assert_eq!(mails.len(), 1, "{name}");
        assert!(mails[0].contains("omar: Front desk at Tidewater West") && !mails[0].contains("North") && !mails[0].contains("left"), "{}", mails[0]);
    }
    assert!(["ada", "omar", "nora", "left"].iter().all(|n| l.mails(&format!("{n}@example.com")).is_empty()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_older_program_leaves_no_right_behind(pool: PgPool) {
    let l = Land::new(pool).await;
    let maya = l.over("maya@example.com", "Club manager", &[l.coast]).await;
    let omar = l.over("omar@example.com", "Front desk", &[l.east]).await;
    let provider = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains) VALUES ($1, 'okta', 'Okta', 'https://example.com', 'x', 'https://example.com', '{example.com}')",
    )
    .bind(provider)
    .execute(&l.app.pool)
    .await
    .unwrap();
    let groups = format!("/v1/sign-in/providers/{provider}/groups");
    let desk = l.role("Front desk").await;
    for group in ["desk", "night", "third"] {
        let r = l.ada.post(&groups, json!({ "group_value": group, "role_id": desk, "clubs": [], "region_id": l.east })).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
    // What the program before this one writes, in its own words. None of it says that it knows regions.
    let old = async |sql: &'static str| sqlx::query(sql).bind(provider).bind(desk).execute(&l.app.pool).await.unwrap();

    // It adds a club: that one is in no region, so nobody comes to it.
    old("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT gen_random_uuid(), 'Tidewater Pier', 'America/New_York', 'USD', 'US' WHERE $1::uuid <> $2::uuid").await;
    assert_eq!(may(&maya, "staff.manage").await, Some([l.north, l.south].into()));
    // It closes one and takes one away. Another with the same id later is in no region.
    old("UPDATE platform.club SET state = 'closed' WHERE name = 'Tidewater South' AND $1::uuid <> $2::uuid").await;
    old("DELETE FROM platform.club WHERE name = 'Tidewater North' AND $1::uuid <> $2::uuid").await;
    assert_eq!(may(&omar, "desk.use").await, None);
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Another one', 'America/New_York', 'USD', 'US')")
        .bind(l.north)
        .execute(&l.app.pool)
        .await
        .unwrap();
    assert_eq!(may(&omar, "desk.use").await, None);

    // It shows Maya without her role and gives her another. The one it could not show ends.
    old("INSERT INTO platform.role_grant (staff_user_id, role_id, clubs) SELECT u.id, $2, ARRAY(SELECT id FROM platform.club WHERE name = 'Tidewater West') FROM platform.staff_user u WHERE u.email = 'maya@example.com' AND $1::uuid <> $2").await;
    assert_eq!((may(&maya, "staff.manage").await, may(&maya, "desk.use").await), (None, Some([l.west].into())));
    assert_eq!(
        l.count("SELECT count(*) FROM platform.role_over o JOIN platform.staff_user u ON u.id = o.staff_user_id WHERE u.email = 'maya@example.com'").await,
        0
    );
    assert_eq!(l.count("SELECT count(*) FROM platform.role_over").await, 1, "Omar was not touched");
    assert_eq!(l.count("SELECT count(*) FROM platform.audit_log WHERE action = 'staff.changed' AND actor->>'kind' = 'harbor'").await, 1);

    // It changes what one group gives, and then where the groups come from, and then it removes the provider.
    let left = "SELECT count(*) FROM platform.group_over";
    old("INSERT INTO platform.group_rule (provider_id, group_value, role_id) VALUES ($1, 'desk', $2)").await;
    assert_eq!(l.count(left).await, 2);
    old("UPDATE platform.sign_in_provider SET name = 'Staff' WHERE id = $1 AND id <> $2").await;
    assert_eq!(l.count(left).await, 2, "a new name decides nothing");
    old("UPDATE platform.sign_in_provider SET groups_claim = 'teams' WHERE id = $1 AND id <> $2").await;
    assert_eq!(l.count(left).await, 0);
    let r = l.ada.post(&groups, json!({ "group_value": "desk", "role_id": desk, "clubs": [], "region_id": l.east })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    old("UPDATE platform.sign_in_provider SET removed_at = now() WHERE id = $1 AND id <> $2").await;
    assert_eq!(l.count(left).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn this_program_keeps_the_rest_when_it_changes_one(pool: PgPool) {
    let l = Land::new(pool).await;
    let provider = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains) VALUES ($1, 'okta', 'Okta', 'https://example.com', 'x', 'https://example.com', '{example.com}')",
    )
    .bind(provider)
    .execute(&l.app.pool)
    .await
    .unwrap();
    let path = format!("/v1/sign-in/providers/{provider}/groups");
    let desk = l.role("Front desk").await;
    let over = json!({ "group_value": "desk", "role_id": desk, "clubs": [], "region_id": l.east });
    let first = l.ada.post(&path, over.clone()).await.body;
    assert_eq!((&first["groups"][0]["region_id"], &first["groups"][0]["clubs"]), (&json!(l.east), &json!([])));
    assert_eq!(l.ada.post(&path, over.clone()).await.status, 409);
    let mut unsaid = over;
    unsaid.as_object_mut().unwrap().remove("clubs");
    assert_eq!(l.ada.post(&path, unsaid).await.status, 422, "an older server would read this as every club");
    let both = l.ada.post(&path, json!({ "group_value": "desk", "role_id": desk, "clubs": [l.west] })).await.body;
    let rules = both["groups"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    for rule in rules {
        let r = l.ada.send("DELETE", &format!("{path}/{}", rule["id"].as_str().unwrap()), None, None).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    assert_eq!(l.ada.get("/v1/sign-in/providers").await.body[0]["groups"], json!([]));

    // Named clubs and regions side by side, one taken away at a time.
    let ben = Browser::staff(&l.app, "ben@example.com", &[]).await;
    for (clubs, regions, reaches) in [
        (vec![l.west], vec![l.east, l.coast], Some(vec![l.north, l.south, l.west])),
        (vec![l.west], vec![l.east], Some(vec![l.north, l.west])),
        (vec![], vec![l.east], Some(vec![l.north])),
        (vec![l.south], vec![], Some(vec![l.south])),
    ] {
        let given = l.give(&l.ada, "ben@example.com", json!([{ "role_id": desk, "clubs": clubs, "regions": regions }])).await;
        assert_eq!(given.status, 200, "{}", given.body);
        assert_eq!((&given.body["roles"][0]["clubs"], given.body["roles"][0]["regions"].as_array().unwrap().len()), (&json!(clubs), regions.len()));
        assert_eq!(may(&ben, "desk.use").await, reaches.map(|r| r.into_iter().collect()));
    }
    assert_eq!(l.give(&l.ada, "ben@example.com", json!([])).await.body["state"], "waiting");
    // A region somebody still needs is not removed.
    l.over("maya@example.com", "Club manager", &[l.empty]).await;
    let remove = async |region: Uuid| l.ada.send("DELETE", &format!("/v1/regions/{region}"), None, None).await.status.as_u16();
    assert_eq!((remove(l.empty).await, remove(l.coast).await, remove(l.east).await), (409, 409, 409));
    assert_eq!(l.give(&l.ada, "maya@example.com", json!([])).await.status, 200);
    assert_eq!(remove(l.empty).await, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_list_can_be_asked_for_a_region_or_a_set(pool: PgPool) {
    let l = Land::new(pool).await;
    let maya = l.over("maya@example.com", "Club manager", &[l.east]).await;
    Browser::staff(&l.app, "south@example.com", &[("Front desk", Some(vec![l.south]))]).await;
    let emails = async |who: &Browser, query: String| -> Vec<String> {
        let r = who.get(&format!("/v1/staff/page?{query}")).await;
        assert_eq!(r.status, 200, "{query}: {}", r.body);
        r.body["rows"].as_array().unwrap().iter().map(|r| r["email"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(emails(&l.ada, format!("where=region_id:any:{}", l.coast)).await, ["maya@example.com", "south@example.com"]);
    assert_eq!(emails(&l.ada, format!("where=region_id:any:{}", l.east)).await, ["maya@example.com"]);
    assert_eq!(emails(&l.ada, format!("scope=region:{}", l.coast)).await, ["ada@example.com", "maya@example.com", "south@example.com"]);
    // Cut to the clubs Maya looks after.
    assert_eq!(emails(&maya, format!("scope=region:{}", l.coast)).await, ["maya@example.com"]);

    let pools = l.ada.post("/v1/club-sets", json!({ "name": "Clubs with a pool", "clubs": [l.north, l.west] })).await;
    assert_eq!(pools.status, 201, "{}", pools.body);
    let away = l.ada.post("/v1/club-sets", json!({ "name": "Open all night", "clubs": [l.west] })).await.body;
    let (pools, away) = (pools.body["id"].as_str().unwrap().to_string(), away["id"].as_str().unwrap().to_string());
    assert_eq!(emails(&l.ada, format!("scope=set:{away}")).await, ["ada@example.com"]);
    let seen = maya.get("/v1/club-sets").await.body;
    assert_eq!((seen.as_array().unwrap().len(), &seen[0]["clubs"], &seen[0]["whole"]), (1, &json!([l.north]), &json!(false)));
    // A region or a set without any of Maya's clubs answers like one that is not there.
    let refused = async |scope: String| {
        let r = maya.get(&format!("/v1/staff/page?scope={scope}")).await;
        (r.status.as_u16(), r.body)
    };
    let missing = refused(format!("region:{NOBODY}")).await;
    assert_eq!(missing.0, 422);
    assert_eq!(refused(format!("set:{away}")).await, missing);
    assert_eq!(refused(format!("region:{}", l.empty)).await, missing);
    assert_eq!(refused(format!("club:{}", l.west)).await, missing);
    let regions = maya.get("/v1/regions").await.body;
    let named: Vec<(&str, &Value, i64)> =
        regions.as_array().unwrap().iter().map(|r| (r["name"].as_str().unwrap(), &r["whole"], r["club_count"].as_i64().unwrap())).collect();
    assert_eq!(named, [("Coast", &json!(false), 1), ("East", &json!(true), 1)]);
    // The overview is about the clubs of the region alone, and never about more than Maya's.
    let clubs = async |who: &Browser, scope: String| -> Vec<Value> {
        let r = who.get(&format!("/v1/overview?scope={scope}")).await;
        assert_eq!(r.status, 200, "{scope}: {}", r.body);
        r.body["clubs"].as_array().unwrap().iter().map(|c| c["id"].clone()).collect()
    };
    assert_eq!(clubs(&l.ada, format!("region:{}", l.coast)).await, [json!(l.north), json!(l.south)]);
    assert_eq!(clubs(&l.ada, format!("region:{}", l.east)).await, [json!(l.north)]);
    assert_eq!(clubs(&maya, format!("region:{}", l.coast)).await, [json!(l.north)]);
    assert_eq!(maya.get(&format!("/v1/overview?scope=club:{}", l.west)).await.status, 422);
    assert_eq!(maya.get("/v1/find/regions?search=ea").await.body["rows"].as_array().unwrap().len(), 1);
    assert_eq!(maya.get("/v1/clubs").await.body[0]["region_id"], json!(l.east));

    // Who has no way to pay is counted where they are at home, and the line opens the list with exactly these.
    for (name, home) in [("Ines", l.north), ("Omar", l.west)] {
        sqlx::query("INSERT INTO people.person (id, first_name, last_name, home_club_id) VALUES (gen_random_uuid(), $1, 'Reed', $2)")
            .bind(name)
            .bind(home)
            .execute(&l.app.pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE people.listed SET lacks_way = true, clubs = ARRAY[$1, $2]").bind(l.north).bind(l.west).execute(&l.app.pool).await.unwrap();
    for (scope, filters, n) in [
        (format!("region:{}", l.coast), vec!["needs:any:way_to_pay".to_string(), format!("region_id:any:{}", l.coast)], 1),
        (format!("club:{}", l.north), vec!["needs:any:way_to_pay".into(), format!("club_id:any:{}", l.north)], 1),
        (format!("set:{pools}"), vec!["needs:any:way_to_pay".into()], 2),
    ] {
        let today = l.ada.get(&format!("/v1/overview?scope={scope}")).await.body;
        let line = today["attention"].as_array().unwrap().iter().find(|a| a["code"] == "no_payment_method").unwrap();
        assert_eq!((&line["filters"], &line["count"]), (&json!(filters), &json!(n)), "{scope}");
        let list = l.ada.get(&format!("/v1/people/page?scope={scope}&where={}", filters.join("&where="))).await.body;
        assert_eq!(list["total"]["count"], n, "{scope}");
    }

    // No role can name a set, and a set is no region.
    let desk = l.role("Front desk").await;
    let over = json!([{ "role_id": desk, "clubs": [], "regions": [pools] }]);
    assert_eq!(l.give(&l.ada, "south@example.com", over).await.status, 422);
    let path = format!("/v1/club-sets/{pools}");
    let less = json!({ "name": "Clubs with a pool", "clubs": [l.west] });
    assert_eq!(l.ada.send("PUT", &path, Some(1), Some(less.clone())).await.status, 200);
    assert_eq!(l.ada.send("PUT", &path, Some(1), Some(less)).await.status, 412);
    assert_eq!(maya.send("DELETE", &path, None, None).await.status, 403);
    assert_eq!(l.ada.send("DELETE", &path, None, None).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_can_be_called_and_found_somewhere_else(pool: PgPool) {
    let app = common::app(pool);
    let boss = Browser::staff(&app, "boss@example.com", &[("Administrator", None)]).await;
    let add = async |name: &str| {
        let made = boss.post("/v1/clubs", json!({ "name": name, "time_zone": "Europe/Amsterdam", "currency": "EUR", "country": "NL" })).await;
        assert_eq!(made.status, 201, "{}", made.body);
        made.body["id"].as_str().unwrap().parse::<Uuid>().unwrap()
    };
    let (north, south) = (add("Tidewater North").await, add("Tidewater South").await);
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Keeper', '{settings.manage}')").execute(&app.pool).await.unwrap();
    let keeper = Browser::staff(&app, "keeper@example.com", &[("Keeper", Some(vec![north]))]).await;
    let (path, other) = (format!("/v1/clubs/{north}"), format!("/v1/clubs/{south}"));

    let read = keeper.get(&path).await.body;
    assert_eq!((&read["name"], &read["address"], &read["country"], &read["currency"]), (&json!("Tidewater North"), &Value::Null, &json!("NL"), &json!("EUR")));
    let version = read["version"].as_i64();
    let done = keeper.send("PATCH", &path, version, Some(json!({ "name": " Tidewater Quay ", "address": "1 Quay Street\n1011 AB Amsterdam" }))).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!((&done.body["name"], &done.body["address"]), (&json!("Tidewater Quay"), &json!("1 Quay Street\n1011 AB Amsterdam")));
    // Bills carry the same address, and its other settings are those every club begins with.
    let bills = boss.get(&format!("{path}/billing")).await.body;
    assert_eq!(bills["settings"]["address"], done.body["address"], "{bills}");

    // Only what is sent changes, and an empty address is none.
    let now = done.body["version"].as_i64();
    let done = keeper.send("PATCH", &path, now, Some(json!({ "address": "" }))).await;
    assert_eq!((&done.body["name"], &done.body["address"]), (&json!("Tidewater Quay"), &Value::Null));
    // Saving what is there already is no change.
    let now = done.body["version"].as_i64();
    let same = keeper.send("PATCH", &path, now, Some(json!({ "name": "Tidewater Quay", "address": "" }))).await;
    assert_eq!((same.status.as_u16(), same.body["version"].as_i64()), (200, now));

    for (what, status, field) in [
        (json!({ "name": "  " }), 422, json!("name")),
        (json!({ "address": "x".repeat(501) }), 422, json!("address")),
        (json!({ "name": "tidewater south" }), 409, Value::Null),
    ] {
        let refused = keeper.send("PATCH", &path, now, Some(what.clone())).await;
        assert_eq!((refused.status.as_u16(), &refused.body["field"]), (status, &field), "{what}");
    }
    // What a club is counted by is not changed here.
    for fixed in ["currency", "country", "time_zone", "state"] {
        assert!(keeper.send("PATCH", &path, now, Some(json!({ fixed: "XX" }))).await.status.is_client_error(), "{fixed}");
    }
    assert_eq!(keeper.send("PATCH", &path, version, Some(json!({ "name": "Late" }))).await.status, 412);
    // At another club, and with a key, nobody may.
    assert_eq!(keeper.get(&other).await.status, 403);
    assert_eq!(keeper.send("PATCH", &other, Some(1), Some(json!({ "name": "Mine" }))).await.status, 403);
    let key = common::with_key(&app, auth::PERMISSIONS).await.with("if-match", &format!("\"{}\"", now.unwrap()));
    assert_eq!(key.send("PATCH", &path, Some(json!({ "name": "By a program" }))).await.status, 403);

    let log = boss.get("/v1/audit-log").await.body;
    let said: Vec<&Value> = log["entries"].as_array().unwrap().iter().filter(|e| e["action"] == "club.changed").collect();
    assert_eq!(said.len(), 2, "{log}");
    assert_eq!((&said[1]["before"]["name"], &said[1]["after"]["name"]), (&json!("Tidewater North"), &json!("Tidewater Quay")));
}
