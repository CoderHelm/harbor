//! Somebody who works at one club: what they reach there, and that the other club is as good as not there.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, email, id, person, place};
use common::{Browser, Client, Reply};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

/// Somebody with these permissions, each at these clubs. None is every club.
async fn works(p: &Place, name: &str, may: &[(&str, Option<Vec<Uuid>>)]) -> Browser {
    let mut roles = Vec::new();
    for (permission, clubs) in may {
        let role = format!("{permission} only");
        sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ($1, ARRAY[$2]) ON CONFLICT DO NOTHING")
            .bind(&role)
            .bind(permission)
            .execute(&p.app.pool)
            .await
            .unwrap();
        roles.push((role, clubs.clone()));
    }
    let roles: Vec<(&str, Option<Vec<Uuid>>)> = roles.iter().map(|(r, c)| (r.as_str(), c.clone())).collect();
    Browser::staff(&p.app, &format!("{name}@example.com"), &roles).await
}

/// Ada is at the first club and Ben at the second. The first to sign in runs everything, so that is none of these.
async fn two(pool: PgPool) -> (Place, Uuid) {
    let p = place(pool).await;
    Browser::staff(&p.app, "first@example.com", &[]).await;
    let ben = person(&p.app.pool, p.other_club, "Ben", "1981-05-06").await;
    email(&p.app.pool, ben, "ben@example.com").await;
    (p, ben)
}

/// The answer for this id is the very one an id that nothing has gets.
async fn not_there(b: &Browser, method: &str, path: &str, this: Uuid, body: Value) {
    assert!(path.contains("{}"), "{path}");
    let ask = async |id: &str| b.send(method, &path.replace("{}", id), Some(1), (method != "GET").then(|| body.clone())).await;
    let (got, nothing) = (ask(&this.to_string()).await, ask(NOBODY).await);
    assert_eq!((got.status.as_u16(), &got.body), (404, &nothing.body), "{method} {path}");
    assert_eq!(nothing.status, 404, "{method} {path}: {}", nothing.body);
}

async fn put(p: &Place, path: &str, bytes: &'static [u8]) -> Value {
    let mut r = axum::http::Request::builder().method("POST").uri(path);
    for (n, v) in &p.staff.headers {
        r = r.header(n, v);
    }
    let reply = tower::ServiceExt::oneshot(harbor::app::router(p.app.clone()), r.body(axum::body::Body::from(bytes)).unwrap()).await.unwrap();
    assert_eq!(reply.status(), 201, "{path}");
    serde_json::from_slice(&axum::body::to_bytes(reply.into_body(), 1_000_000).await.unwrap()).unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_desk_knows_the_people_of_its_club(pool: PgPool) {
    let (p, ben) = two(pool).await;
    let (north, south) = (p.club, p.other_club);
    let here = works(&p, "grace", &[("desk.use", Some(vec![north])), ("people.read", Some(vec![north])), ("memberships.except", Some(vec![north]))]).await;
    let found = async |text: &str| {
        let r = here.get(&format!("/v1/desk/find?club_id={north}&text={text}")).await;
        r.body["people"].as_array().unwrap_or_else(|| panic!("{}", r.body)).len()
    };
    assert_eq!((found("Ada").await, found("Ben").await), (1, 0));
    let card = format!("/v1/desk/people/{{}}?club_id={north}");
    assert_eq!(here.get(&card.replace("{}", &p.ada.to_string())).await.status, 200);
    not_there(&here, "GET", &card, ben, json!({})).await;
    assert_eq!(here.get(&format!("/v1/desk/people/{}?club_id={south}", p.ada)).await.status, 403);
    let pass = json!({ "value": "TW1" });
    assert_eq!(here.post(&format!("/v1/people/{}/cards", p.ada), pass.clone()).await.status, 201);
    assert_eq!(here.get(&format!("/v1/people/{}/entry-code", p.ada)).await.status, 200);
    not_there(&here, "GET", "/v1/people/{}/cards", ben, json!({})).await;
    not_there(&here, "POST", "/v1/people/{}/cards", ben, pass).await;
    not_there(&here, "POST", "/v1/people/{}/cards/end", ben, json!({ "value": "TW1", "reason": "Lost" })).await;
    not_there(&here, "GET", "/v1/people/{}/entry-code", ben, json!({})).await;
    not_there(&here, "GET", "/v1/people/{}/photo", ben, json!({})).await;

    let enters = |who: Uuid, club: Uuid| json!({ "club_id": club, "person_id": who, "let_in": true, "note": "Knows them" });
    assert_eq!(here.post("/v1/desk/entries", enters(ben, north)).await.status, 404);
    assert_eq!(here.post("/v1/desk/entries", enters(p.ada, south)).await.status, 403);
    let away = id(&p.signed_in().await.made("/v1/desk/entries", enters(ben, south)).await);
    not_there(&here, "POST", "/v1/desk/entries/{}/undo", away, json!({})).await;
    let mine = here.post("/v1/desk/entries", enters(p.ada, north)).await;
    assert_eq!(mine.status, 201, "{}", mine.body);
    let listed = here.get("/v1/desk/entries").await.body.to_string();
    assert!(listed.contains(&p.ada.to_string()) && !listed.contains(&ben.to_string()), "{listed}");

    let guest = |host: Uuid, club: Uuid| json!({ "club_id": club, "host_person_id": host, "name": "Una" });
    assert_eq!(here.post("/v1/desk/guests", guest(ben, north)).await.status, 404);
    let away = id(&p.made("/v1/desk/guests", guest(ben, south)).await);
    not_there(&here, "POST", "/v1/desk/guests/{}/cancel", away, json!({})).await;
    let note = |only: bool| json!({ "body": "Left a racket", "at_desk": true, "club_id": south, "club_only": only });
    for (who, only) in [(ben, false), (p.ada, true)] {
        let note = id(&p.made(&format!("/v1/people/{who}/notes"), note(only)).await);
        not_there(&here, "POST", "/v1/desk/notes/{}/done", note, json!({})).await;
        assert!(p.one::<bool>("SELECT bool_and(at_desk) FROM people.person_note").await, "it still comes up at the other desk");
    }

    // Somebody who comes in with a card in their hand is known to the desk from then on, for the day.
    p.signed_in().await.made("/v1/desk/entries", enters(ben, north)).await;
    assert_eq!((found("Ben").await, here.get(&card.replace("{}", &ben.to_string())).await.status.as_u16()), (1, 200));
    assert_eq!(here.get(&format!("/v1/people/{ben}")).await.status, 404, "their page stays closed");
}

/// Money somebody owes at this club.
async fn owes(p: &Place, who: Uuid, club: Uuid, minor: i64) {
    let account = common::desk::account(&p.app.pool, who, club).await;
    let (mut tx, txn) = (p.app.pool.begin().await.unwrap(), Uuid::now_v7());
    for (code, account, amount) in [("receivable", Some(account), minor), ("opening", None, -minor)] {
        sqlx::query("INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor) VALUES ($1, $2, current_date, $3, $4, $5, 'USD', '{}')")
            .bind(Uuid::now_v7())
            .bind(txn)
            .bind(code)
            .bind(account)
            .bind(amount)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_visitor_is_served_at_the_door_and_nothing_else_of_them_opens(pool: PgPool) {
    let (p, ben) = two(pool).await;
    let (north, south) = (p.club, p.other_club);
    let every = ["desk.use", "people.read", "people.write", "documents.read", "documents.write", "health.read", "messages.send", "access.manage"];
    let here = works(&p, "grace", &every.map(|may| (may, Some(vec![north])))).await;
    asks_for_a_waiver(&p).await;
    let paper = signs(&p, ben, "Ben Moss").await;
    // What was signed at one club counts at every other that asks for the same text, so this club asks for more.
    let pool_rules = p.template("form", "Pool rules", "I shower first.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": pool_rules, "club_id": north })).await;
    let doctor = id(&put(&p, &format!("/v1/people/{ben}/attachments?name=doctor.pdf&private=true"), b"%PDF-1.7 x").await);
    let mia = person(&p.app.pool, south, "Mia", "2018-01-02").await;
    let home = Uuid::now_v7();
    sqlx::query("INSERT INTO people.household (id, name, primary_person_id) VALUES ($1, 'Moss', $2)").bind(home).bind(ben).execute(&p.app.pool).await.unwrap();
    for who in [ben, mia] {
        sqlx::query("INSERT INTO people.household_member (id, household_id, person_id, role) VALUES ($1, $2, $3, 'other')")
            .bind(Uuid::now_v7())
            .bind(home)
            .bind(who)
            .execute(&p.app.pool)
            .await
            .unwrap();
    }
    owes(&p, ben, south, 98_700).await;
    let strict = json!({ "club_id": north, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(strict)).await.status, 200);
    let enters = |club: Uuid| json!({ "club_id": club, "person_id": ben, "let_in": true, "note": "Knows them" });
    let manager = p.signed_in().await;
    manager.made("/v1/desk/entries", enters(south)).await;
    manager.made("/v1/desk/entries", enters(north)).await;

    // Where both are known, the household is written with the whole name, and whether each may come in.
    let home = p.staff.get(&format!("/v1/desk/people/{ben}?club_id={south}")).await.body["household"][0].clone();
    assert_eq!((&home["name"], &home["allowed"], &home["reason"]), (&json!("Mia Moss"), &json!(false), &json!("no_membership")), "{home}");
    // The desk sees who it is, what this club still asks them to sign, and only the visits here.
    let card = here.get(&format!("/v1/desk/people/{ben}?club_id={north}")).await;
    assert_eq!((card.status.as_u16(), &card.body["first_name"], &card.body["visits_this_month"]), (200, &json!("Ben"), &json!(1)), "{}", card.body);
    let says = card.body.to_string();
    for hidden in ["987.00", "Mia", "inhaler", "doctor"] {
        assert!(!says.contains(hidden), "{hidden}: {says}");
    }
    assert_ne!(card.body["decision"]["reason"], "owes", "{says}");
    assert!(card.body["todos"].as_array().unwrap().iter().all(|t| t["code"] != "owes"), "{says}");
    assert!(card.body["payers"].as_array().unwrap().iter().all(|x| x["owes_minor"] == 0), "{says}");
    let here_only =
        here.post(&format!("/v1/people/{ben}/sign-links"), json!({ "address": "https://harbor.example.com", "at_desk": true, "club_id": north })).await;
    assert_eq!(here_only.status, 201, "{}", here_only.body);

    // Everything else is as good as not there.
    for path in ["", "/papers", "/consents", "/message-reader", "/language", "/cards", "/entry-code"] {
        not_there(&here, "GET", &format!("/v1/people/{{}}{path}"), ben, json!({})).await;
    }
    not_there(&here, "GET", "/v1/documents/{}/file", paper, json!({})).await;
    not_there(&here, "GET", "/v1/documents/{}/health-answers", paper, json!({})).await;
    not_there(&here, "GET", "/v1/attachments/{}/file", doctor, json!({})).await;
    not_there(&here, "POST", "/v1/people/{}/sign-links", ben, json!({ "address": "https://harbor.example.com" })).await;
    not_there(&here, "POST", "/v1/people/{}/cards", ben, json!({ "value": "TW9" })).await;

    // A day later the desk does not know them any more.
    sqlx::query("ALTER TABLE access.entry DISABLE TRIGGER USER").execute(&p.app.pool).await.unwrap();
    sqlx::query("UPDATE access.entry SET happened_at = happened_at - interval '25 hours'").execute(&p.app.pool).await.unwrap();
    not_there(&here, "GET", &format!("/v1/desk/people/{{}}?club_id={north}"), ben, json!({})).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_may_walk_in_everywhere_is_known_at_every_desk(pool: PgPool) {
    let (p, ben) = two(pool).await;
    common::desk::member(&p.app.pool, ben, &[ben], p.other_club, p.plan, "active").await;
    let here = works(&p, "grace", &[("desk.use", Some(vec![p.club]))]).await;
    let sees = async || here.get(&format!("/v1/desk/people/{ben}?club_id={}", p.club)).await.status.as_u16();
    assert_eq!(sees().await, 404);
    let hours = json!({ "stretches": [{ "every_club": true, "days": [1, 2, 3, 4, 5, 6, 7], "opens": 0, "closes": 1440 }] });
    assert_eq!(p.staff.send("PUT", &format!("/v1/access/plans/{}", p.plan), Some(hours)).await.status, 200);
    assert_eq!(sees().await, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_till_belongs_to_its_club(pool: PgPool) {
    let (p, ben) = two(pool).await;
    let (north, south) = (p.club, p.other_club);
    let here = works(&p, "grace", &[("desk.use", Some(vec![north])), ("access.manage", Some(vec![north]))]).await;
    let ways = json!({ "club_id": south, "methods": ["cash", "on_account"] });
    assert_eq!(here.send("PUT", "/v1/desk/pay-methods", None, Some(ways.clone())).await.status, 403);
    assert_eq!(p.staff.send("PUT", "/v1/desk/pay-methods", Some(ways)).await.status, 200);
    let point = json!({ "club_id": south, "name": "South desk", "kind": "desk" });
    assert_eq!(here.post("/v1/access/points", point.clone()).await.status, 403);
    let desk = id(&p.made("/v1/access/points", point).await);
    let item = |club: Uuid, name: &str, price: i64| json!({ "club_id": club, "name": name, "barcodes": ["BC"], "price_minor": price, "tax_rate": 0, "counted": true, "on_hand": 10 });
    let balls = id(&p.made("/v1/stock", item(north, "Balls", 500)).await);

    // The price is a club's own. The name is not once another club sells it too.
    let price = async |b: &Browser, name: &str, minor: i64, version: i64| {
        let r = b.send("PUT", &format!("/v1/stock/{balls}"), Some(version), Some(item(north, name, minor))).await;
        r.status.as_u16()
    };
    assert_eq!(price(&here, "Tennis balls", 500, 1).await, 200);
    let moved = json!({ "club_id": north, "kind": "transfer", "quantity": 4, "to_club_id": south });
    assert_eq!(here.post(&format!("/v1/stock/{balls}/movements"), moved.clone()).await.status, 403);
    p.made(&format!("/v1/stock/{balls}/movements"), moved).await;
    let version = p.staff.get(&format!("/v1/stock?club_id={north}")).await.body[0]["version"].as_i64().unwrap();
    assert_eq!(price(&here, "Balls", 500, version).await, 403);
    assert_eq!(price(&here, "Tennis balls", 600, version).await, 200);
    assert_eq!(here.send("POST", &format!("/v1/stock/{balls}/retire"), Some(1), Some(json!({}))).await.status, 403);
    assert_eq!(here.get(&format!("/v1/stock/{balls}/movements?club_id={south}")).await.status, 403);

    // Whoever only works at the desk counts and moves what is there. What is sold, and for how much, is not theirs.
    let desk_only = works(&p, "hal", &[("desk.use", Some(vec![north]))]).await;
    assert_eq!(price(&desk_only, "Tennis balls", 1, version + 1).await, 403);
    assert_eq!(desk_only.post("/v1/stock", item(north, "Grip", 1)).await.status, 403);
    let came = json!({ "club_id": north, "kind": "delivery", "quantity": 3 });
    assert_eq!(desk_only.post(&format!("/v1/stock/{balls}/movements"), came).await.status, 201);

    let cash = |minor: i64| json!([{ "method": "cash", "amount_minor": minor }]);
    let sale = |club: Uuid, point: Uuid, who: Uuid, minor: i64| json!({ "club_id": club, "point_id": point, "person_id": who, "lines": [{ "item_id": balls, "quantity": 1, "unit_minor": minor }], "payments": cash(minor) });
    let drawer = |point: Uuid| json!({ "point_id": point, "float_minor": 1000 });
    let own = here.post("/v1/desk/drawers", drawer(p.desk)).await;
    assert_eq!(own.status, 201, "{}", own.body);
    assert_eq!(here.post("/v1/desk/drawers", drawer(desk)).await.body, here.post("/v1/desk/drawers", drawer(NOBODY.parse().unwrap())).await.body);
    let away = id(&p.made("/v1/desk/drawers", drawer(desk)).await);
    not_there(&here, "POST", "/v1/desk/drawers/{}/count", away, json!({ "counted_minor": 1000 })).await;

    let nobody = NOBODY.parse().unwrap();
    let to = async |who: Uuid| here.post("/v1/desk/sales", sale(north, p.desk, who, 600)).await;
    assert_eq!((to(ben).await.status.as_u16(), to(ben).await.body), (422, to(nobody).await.body));
    let sold = to(p.ada).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    let away = p.signed_in().await.made("/v1/desk/sales", sale(south, desk, ben, 500)).await;
    not_there(&here, "GET", "/v1/desk/sales/{}", id(&away), json!({})).await;
    let back = json!({ "point_id": p.desk, "lines": [{ "line_id": away["lines"][0]["id"], "quantity": 1, "to_shelf": true }], "reason": "Wrong size", "payments": cash(500) });
    not_there(&here, "POST", "/v1/desk/sales/{}/returns", id(&away), back).await;
    let listed = here.get("/v1/desk/sales").await.body.to_string();
    assert!(listed.contains(&id(&sold.body).to_string()) && !listed.contains(&id(&away).to_string()), "{listed}");
    let pays = |who: Uuid| json!({ "club_id": north, "point_id": p.desk, "person_id": who, "payments": cash(500) });
    let refused = here.post("/v1/desk/payments", pays(ben)).await;
    assert_eq!((refused.status.as_u16(), &refused.body), (422, &here.post("/v1/desk/payments", pays(nobody)).await.body));

    // Doors and the machines at them.
    let machine = |point: Uuid| json!({ "point_id": point, "name": "Tablet", "kind": "desk" });
    let refused = here.post("/v1/access/machines", machine(desk)).await;
    assert_eq!((refused.status.as_u16(), &refused.body), (422, &here.post("/v1/access/machines", machine(nobody)).await.body));
    assert_eq!(here.post("/v1/access/machines", machine(p.desk)).await.status, 201);
    p.made("/v1/access/machines", machine(desk)).await;
    let away: Uuid = sqlx::query_scalar("SELECT id FROM access.machine WHERE club_id = $1").bind(south).fetch_one(&p.app.pool).await.unwrap();
    not_there(&here, "POST", "/v1/access/machines/{}/code", away, json!({})).await;
    not_there(&here, "POST", "/v1/access/machines/{}/switch-off", away, json!({ "reason": "Gone" })).await;
    assert_eq!(here.get("/v1/access/machines").await.body.as_array().unwrap().len(), 1);
    not_there(&here, "POST", "/v1/access/points/{}/close", desk, json!({})).await;
}

/// Signs the paper this person has open for themselves, and gives its id.
async fn signs(p: &Place, who: Uuid, name: &str) -> Uuid {
    let r = p.post(&format!("/v1/people/{who}/sign-links"), json!({ "address": "https://harbor.example.com" })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let phone = Client::new(&p.app).with("x-harbor-link", r.body["url"].as_str().unwrap().split_once('#').unwrap().1);
    agrees(&phone).await;
    let page = phone.get("/v1/sign").await.body;
    let paper = page["papers"].as_array().unwrap().iter().find(|x| x["person_id"] == json!(who)).unwrap_or_else(|| panic!("{page}")).clone();
    let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": name, "agreed": true, "answers": { "asthma": "An inhaler" } });
    let r = phone.send("POST", "/v1/sign", Some(body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    sqlx::query_scalar("SELECT id FROM documents.document WHERE person_id = $1").bind(who).fetch_one(&p.app.pool).await.unwrap()
}

async fn asks_for_a_waiver(p: &Place) -> Uuid {
    let questions = json!([{ "key": "asthma", "label": "Anything about breathing?", "type": "text", "health": true }]);
    let waiver = p.template("waiver", "Waiver", "I know the risks.", questions).await;
    for club in [p.club, p.other_club] {
        p.made("/v1/document-requirements", json!({ "template_id": waiver, "club_id": club })).await;
    }
    waiver
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_stay_with_the_club_they_were_signed_for(pool: PgPool) {
    let (p, ben) = two(pool).await;
    let (north, south) = (p.club, p.other_club);
    let at = || Some(vec![north]);
    let here = works(&p, "grace", &[("documents.read", at()), ("documents.write", at()), ("settings.manage", at())]).await;
    let waiver = asks_for_a_waiver(&p).await;
    let (ours, theirs) = (signs(&p, p.ada, "Ada Moss").await, signs(&p, ben, "Ben Moss").await);

    assert_eq!(here.get(&format!("/v1/people/{}/papers", p.ada)).await.body["documents"].as_array().unwrap().len(), 1);
    not_there(&here, "GET", "/v1/people/{}/papers", ben, json!({})).await;
    assert_eq!(here.get(&format!("/v1/people/{}/papers?club_id={south}", p.ada)).await.status, 403);
    assert_ne!(here.get(&format!("/v1/documents/{ours}/file")).await.status, 404);
    not_there(&here, "GET", "/v1/documents/{}/file", theirs, json!({})).await;
    not_there(&here, "POST", "/v1/documents/{}/take-back", theirs, json!({ "why": "A mistake" })).await;
    not_there(&here, "POST", "/v1/people/{}/sign-links", ben, json!({ "address": "https://harbor.example.com" })).await;
    let for_ada = json!({ "address": "https://harbor.example.com", "club_id": south });
    assert_eq!(here.post(&format!("/v1/people/{}/sign-links", p.ada), for_ada).await.status, 403);

    let file = |who: Uuid| format!("/v1/people/{who}/attachments?name=school.pdf");
    let (mine, away) = (id(&put(&p, &file(p.ada), b"%PDF-1.7 x").await), id(&put(&p, &file(ben), b"%PDF-1.7 y").await));
    assert_eq!(here.get(&format!("/v1/attachments/{mine}/file")).await.status, 200);
    not_there(&here, "GET", "/v1/attachments/{}/file", away, json!({})).await;
    not_there(&here, "POST", "/v1/attachments/{}/remove", away, json!({ "why": "Not theirs" })).await;

    let asked = here.get("/v1/document-requirements").await.body;
    assert!(asked.as_array().unwrap().iter().all(|r| r["club_id"] == json!(north)) && asked[0].is_object(), "{asked}");
    let other: Uuid = sqlx::query_scalar("SELECT id FROM documents.requirement WHERE club_id = $1").bind(south).fetch_one(&p.app.pool).await.unwrap();
    not_there(&here, "POST", "/v1/document-requirements/{}/end", other, json!({})).await;
    assert_eq!(here.post("/v1/document-requirements", json!({ "template_id": waiver })).await.status, 403, "that is for every club");
    assert_eq!(here.get("/v1/document-templates").await.body[0]["signed_count"], 1, "only what was signed here is counted");

    not_there(&here, "POST", "/v1/people/{}/hold", ben, json!({ "why": "A letter from a lawyer" })).await;
    assert_eq!(here.post(&format!("/v1/people/{}/hold", p.ada), json!({ "why": "A letter from a lawyer" })).await.status, 201);
    assert_eq!(here.post(&format!("/v1/people/{}/hold/end", p.ada), json!({})).await.status, 403);
    assert_eq!(here.post(&format!("/v1/people/{}/papers/forget", p.ada), json!({ "why": "They asked" })).await.status, 403);

    let paper = |who: &str| json!({ "person_id": who, "template_id": waiver, "signed_on": "2024-01-02", "signed_name": "Ben Moss" });
    let before = |club: Value| json!({ "club_id": club, "signed_in": "the old system", "papers": [paper(&ben.to_string()), paper(NOBODY)] });
    let said = here.post("/v1/documents/signed-before", before(json!(north))).await;
    assert_eq!((said.status.as_u16(), &said.body["written"]), (200, &json!(0)), "{}", said.body);
    assert_eq!(said.body["problems"][0]["detail"], said.body["problems"][1]["detail"], "{}", said.body);
    for club in [json!(south), Value::Null] {
        assert_eq!(here.post("/v1/documents/signed-before", before(club)).await.status, 403);
    }
    let child = person(&p.app.pool, south, "Mia", "2018-01-02").await;
    let tie = Uuid::now_v7();
    sqlx::query("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT $1, $2, $3, code, ARRAY['sign_for'] FROM people.relationship_kind LIMIT 1")
        .bind(tie)
        .bind(ben)
        .bind(child)
        .execute(&p.app.pool)
        .await
        .unwrap();
    not_there(&here, "PUT", "/v1/relationships/{}/proof", tie, json!({ "how": "Saw the papers" })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn health_is_read_at_the_club_the_role_is_for(pool: PgPool) {
    let (p, ben) = two(pool).await;
    asks_for_a_waiver(&p).await;
    let (ours, theirs) = (signs(&p, p.ada, "Ada Moss").await, signs(&p, ben, "Ben Moss").await);
    let private = |who: Uuid| format!("/v1/people/{who}/attachments?name=doctor.pdf&private=true");
    let (mine, away) = (id(&put(&p, &private(p.ada), b"%PDF-1.7 x").await), id(&put(&p, &private(ben), b"%PDF-1.7 y").await));
    let nurse = works(&p, "nurse", &[("documents.read", None), ("health.read", Some(vec![p.club]))]).await;
    let desk = works(&p, "grace", &[("documents.read", None)]).await;

    let answers = "/v1/documents/{}/health-answers";
    let read: Reply = nurse.get(&answers.replace("{}", &ours.to_string())).await;
    assert_eq!((read.status.as_u16(), &read.body[0]["value"]), (200, &json!("An inhaler")), "{}", read.body);
    not_there(&nurse, "GET", answers, theirs, json!({})).await;
    assert_eq!(nurse.get(&format!("/v1/attachments/{mine}/file")).await.status, 200);
    not_there(&nurse, "GET", "/v1/attachments/{}/file", away, json!({})).await;
    let name = async |b: &Browser, who: Uuid| b.get(&format!("/v1/people/{who}/papers")).await.body["attachments"][0]["name"].clone();
    assert_eq!((name(&nurse, p.ada).await, name(&nurse, ben).await), (json!("doctor.pdf"), json!("Private file")));

    // The role at a desk does not come with it.
    assert_eq!(desk.get(&answers.replace("{}", &ours.to_string())).await.status, 403);
    assert_eq!((name(&desk, p.ada).await, desk.get(&format!("/v1/attachments/{mine}/file")).await.status.as_u16()), (json!("Private file"), 403));
    let given: Vec<String> = p.one("SELECT permissions FROM platform.role WHERE name = 'Front desk'").await;
    assert!(!given.iter().any(|g| g == "health.read"));
    // Everything about a person holds the papers of every club.
    let export = works(&p, "eve", &[("export.read", None), ("health.read", Some(vec![p.club]))]).await;
    assert_eq!(export.post(&format!("/v1/people/{}/export", p.ada), json!({})).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_reads_and_changes_its_own_messages(pool: PgPool) {
    let (p, ben) = two(pool).await;
    let (north, south) = (p.club, p.other_club);
    p.sends().await;
    let mut rule = p.rule();
    rule["club_id"] = json!(south);
    assert_eq!(p.staff.send("PUT", "/v1/message-rules", Some(rule.clone())).await.status, 200);
    let at = || Some(vec![north]);
    let here = works(&p, "grace", &[("messages.send", at()), ("people.read", at()), ("people.write", at()), ("settings.manage", at())]).await;
    for who in [p.ada, ben] {
        let mut tx = p.app.pool.begin().await.unwrap();
        harbor::change::event(&mut tx, &json!({ "kind": "system" }), "person.created", ("person", who), 1, json!({})).await.unwrap();
        tx.commit().await.unwrap();
    }
    p.app.run(Job::Route, None).await.unwrap();
    let all = p.staff.get("/v1/messages?kind=welcome").await.body.to_string();
    assert!(all.contains(&ben.to_string()) && all.contains(&p.ada.to_string()), "{all}");
    let mine = here.get("/v1/messages?kind=welcome").await.body.to_string();
    assert!(!mine.contains(&ben.to_string()) && mine.contains(&p.ada.to_string()), "{mine}");

    let yes = json!({ "channel": "email", "purpose": "news", "agreed": true, "how": "At the desk" });
    assert_eq!(here.post(&format!("/v1/people/{}/consents", p.ada), yes.clone()).await.status, 201);
    not_there(&here, "POST", "/v1/people/{}/consents", ben, yes).await;
    not_there(&here, "GET", "/v1/people/{}/consents", ben, json!({})).await;
    not_there(&here, "GET", "/v1/people/{}/language", ben, json!({})).await;
    not_there(&here, "GET", "/v1/people/{}/message-reader", ben, json!({})).await;
    not_there(&here, "PUT", "/v1/people/{}/language", ben, json!({ "language": "en" })).await;

    for address in ["ada@example.com", "ben@example.com"] {
        sqlx::query("INSERT INTO messages.address_stop (id, channel, address, why) VALUES ($1, 'email', $2, 'came_back')")
            .bind(Uuid::now_v7())
            .bind(address)
            .execute(&p.app.pool)
            .await
            .unwrap();
    }
    let stops = here.get("/v1/message-stops").await.body;
    assert_eq!((stops.as_array().unwrap().len(), &stops[0]["address"]), (1, &json!("ada@example.com")));
    let theirs: Uuid = p.one("SELECT id FROM messages.address_stop WHERE address LIKE 'ben%'").await;
    not_there(&here, "POST", "/v1/message-stops/{}/lift", theirs, json!({ "how": "It works again" })).await;
    assert_eq!(here.post(&format!("/v1/message-stops/{}/lift", id(&stops[0])), json!({ "how": "It works again" })).await.status, 204);

    // A club writes its own words. Those every club shares are for someone who works for all of them.
    let text = json!({ "subject": "Hello", "blocks": [], "sms": "" });
    for (club, answer) in [(json!(south), 403), (Value::Null, 403), (json!(north), 200)] {
        let draft = json!({ "club_id": club, "language": "en", "text": text, "version": 0 });
        let r = here.send("PUT", "/v1/message-kinds/welcome/draft", None, Some(draft)).await;
        assert_eq!(r.status.as_u16() == 403, answer == 403, "{club}: {}", r.body);
    }
    let read = async |query: String| here.get(&format!("/v1/message-kinds/welcome/text{query}")).await.status.as_u16();
    assert_eq!((read(String::new()).await, read(format!("?club_id={north}")).await, read(format!("?club_id={south}")).await), (200, 200, 403));
    assert_eq!(here.send("PUT", "/v1/message-rules", None, Some(rule)).await.status, 403);
    assert_eq!(here.get(&format!("/v1/message-rules?club_id={north}")).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn more_rights_for_somebody_take_knowing_both(pool: PgPool) {
    let (p, _) = two(pool).await;
    let child = person(&p.app.pool, p.other_club, "Mia", "2018-01-02").await;
    let here = works(&p, "grace", &[("people.read", Some(vec![p.club])), ("people.write", Some(vec![p.club]))]).await;
    let both = works(&p, "lin", &[("people.read", None), ("people.write", None)]).await;
    let made = both
        .post(
            "/v1/relationships",
            json!({ "from_person_id": p.ada, "to_person_id": child, "kind": "guardian", "rights": ["book_for", "pick_up"], "ends_on": "2099-06-30" }),
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    let path = format!("/v1/relationships/{}", id(&made.body));
    let change = async |who: &Browser, version: i64, rights: Value, until: Value| {
        who.send("PATCH", &path, Some(version), Some(json!({ "rights": rights, "ends_on": until }))).await
    };

    // One more right, a later day or no end at all is for somebody who knows them both.
    for (rights, until) in [
        (json!(["book_for", "pick_up", "sign_for"]), json!("2099-06-30")),
        (json!(["sign_for"]), json!("2099-06-30")),
        (json!(["book_for", "pick_up"]), json!("2099-07-01")),
        (json!(["book_for", "pick_up"]), Value::Null),
    ] {
        let r = change(&here, 1, rights, until).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("forbidden")), "{}", r.body);
    }
    // Fewer rights and an earlier day are not. Nor is saving it as it stands.
    assert_eq!(change(&here, 1, json!(["book_for", "pick_up"]), json!("2099-06-30")).await.status, 200);
    let less = change(&here, 2, json!(["book_for"]), json!("2099-05-31")).await;
    assert_eq!((less.status.as_u16(), &less.body["rights"]), (200, &json!(["book_for"])), "{}", less.body);
    assert_eq!(here.send("POST", &format!("{path}/end"), Some(3), None).await.status, 200);

    // What has ended does not come back from here either.
    assert_eq!(change(&here, 4, json!(["book_for"]), Value::Null).await.status, 403);
    let back = change(&both, 4, json!(["book_for", "sign_for"]), Value::Null).await;
    assert_eq!((back.status.as_u16(), &back.body["ends_on"]), (200, &Value::Null), "{}", back.body);

    // A tie that ran out by its day keeps its rights in the record, and is brought back by a later day only.
    sqlx::query("UPDATE people.relationship SET starts_on = '2020-01-01', ends_on = '2020-02-01'").execute(&p.app.pool).await.unwrap();
    assert_eq!(change(&here, 5, json!(["book_for"]), json!("2099-01-01")).await.status, 403);
}
