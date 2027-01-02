#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Days, NaiveDate};
use common::{Browser, Client, Reply, actor, app, day, folder, shape, with_key};
use harbor::app::App;
use harbor::catalog;
use harbor::imports::run_folder;
use harbor::{auth, content, demo, export};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PLANS: &str = "id,name,description,billing_cadence,commitment_months,notice_days,people_covered\nL1,One Club,Your home club.,monthly,,30,1\n";

async fn staff(app: &App, name: &str) -> Client {
    let email = format!("{}@example.com", name.to_lowercase());
    auth::sign_in_link(&app.pool, &email, name).await.unwrap();
    let signed_in = Browser::staff(app, &email, &[("Administrator", None)]).await;
    Client::new(app).with("cookie", &format!("harbor={}", signed_in.token())).with("x-harbor-request", "1")
}

/// The same person, saying which version they looked at.
fn at(who: &Client, version: i64) -> Client {
    Client { app: who.app.clone(), headers: who.headers.clone() }.with("if-match", &format!("\"{version}\""))
}

fn ok(reply: Reply) -> Value {
    assert!(reply.status.is_success(), "{} {}", reply.status, reply.body);
    reply.body
}

fn refused(reply: &Reply, status: u16, words: &str) {
    assert_eq!(reply.status, status, "{}", reply.body);
    assert!(reply.body.to_string().contains(words), "{} does not say {words}", reply.body);
}

/// A form, which nobody has to approve. `Club::open` lets them be written.
fn form(name: &str, clubs: Value) -> Value {
    json!({ "name": name, "questions": [{ "question": "Can you swim?", "answer": "yes_no" }], "clubs": clubs })
}

/// What a club says about itself, which nobody has to approve either.
fn about(name: &str, clubs: Value) -> Value {
    json!({ "name": name, "clubs": clubs, "about": [{ "type": "text", "text": [{ "text": "Come by." }] }] })
}

fn usd(n: i64) -> Value {
    json!({ "amount_minor": n, "currency": "USD" })
}

/// One club and one plan from an import, two people who may do everything, and a price.
struct Club {
    app: App,
    ada: Client,
    ben: Client,
    club: Uuid,
    plan: Uuid,
    price: String,
}

impl Club {
    async fn open(pool: PgPool) -> Club {
        let app = app(pool.clone());
        // Forms are written as papers now. Here they stand for any kind that nobody has to approve.
        sqlx::query("UPDATE catalog.kind SET ended = false WHERE code = 'form'").execute(&pool).await.unwrap();
        run_folder(&app, &folder(&[("plans", PLANS)]), "one", false, &actor()).await.unwrap();
        let club = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&pool).await.unwrap();
        let plan = sqlx::query_scalar("SELECT id FROM catalog.plan").fetch_one(&pool).await.unwrap();
        let (ada, ben) = (staff(&app, "Ada").await, staff(&app, "Ben").await);
        let mut c = Club { app, ada, ben, club, plan, price: String::new() };
        c.price = c.out("price", json!({ "product": plan, "amount": usd(10_000) }), None).await;
        c
    }
    async fn write(&self, kind: &str, values: Value) -> String {
        ok(self.ada.send("POST", "/v1/content", Some(json!({ "kind": kind, "values": values }))).await)["id"].as_str().unwrap().into()
    }
    /// The version of its draft.
    async fn version(&self, id: &str) -> i64 {
        ok(self.ada.get(&format!("/v1/content/{id}")).await)["draft"]["version"].as_i64().unwrap()
    }
    async fn approve(&self, id: &str) {
        let v = self.version(id).await;
        ok(at(&self.ben, v).send("POST", &format!("/v1/content/{id}/answer"), Some(json!({ "approved": true }))).await);
    }
    async fn publish(&self, id: &str, on: Option<NaiveDate>) -> Reply {
        let v = self.version(id).await;
        at(&self.ada, v).send("POST", &format!("/v1/content/{id}/publish"), Some(json!({ "starts_on": on }))).await
    }
    /// Written by Ada, approved by Ben, and published.
    async fn out(&self, kind: &str, values: Value, on: Option<NaiveDate>) -> String {
        let id = self.write(kind, values).await;
        self.approve(&id).await;
        ok(self.publish(&id, on).await);
        id
    }
    async fn change(&self, id: &str, values: Value) {
        ok(self.ada.send("POST", &format!("/v1/content/{id}/draft"), None).await);
        let v = self.version(id).await;
        ok(at(&self.ada, v).send("PATCH", &format!("/v1/content/{id}/draft"), Some(json!({ "values": values }))).await);
    }
    async fn costs(&self, on: NaiveDate) -> Option<i64> {
        catalog::price_for(&mut self.app.pool.acquire().await.unwrap(), self.plan, self.club, None, on).await.unwrap().map(|p| p.amount_minor)
    }
    async fn today(&self) -> NaiveDate {
        catalog::today(&mut self.app.pool.acquire().await.unwrap(), self.club).await.unwrap()
    }
    async fn number(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.app.pool).await.unwrap()
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_goes_from_draft_to_a_version_that_names_who(pool: PgPool) {
    let c = Club::open(pool).await;
    c.change(&c.price, json!({ "amount": usd(12_000) })).await;
    // Nothing a member sees has changed yet.
    assert_eq!(c.costs(c.today().await).await, Some(10_000));
    refused(&c.publish(&c.price, None).await, 409, "A second person has to approve this first.");
    c.approve(&c.price).await;
    let out = ok(c.publish(&c.price, None).await);
    assert_eq!((&out["draft"], &out["live"]["number"], &out["live"]["values"]["amount"]), (&Value::Null, &json!(2), &usd(12_000)));
    assert_eq!(
        (&out["live"]["written_by"][0]["name"], &out["live"]["approved_by"]["name"], &out["live"]["published_by"]["name"]),
        (&json!("Ada"), &json!("Ben"), &json!("Ada"))
    );
    assert_eq!(c.costs(c.today().await).await, Some(12_000));
    let history = ok(c.ada.get(&format!("/v1/content/{}/history", c.price)).await);
    assert_eq!(history[0]["changes"][0], json!({ "field": "amount", "label": "Price", "before": "100.00 USD", "after": "120.00 USD", "long": false }));
    assert_eq!((history[0]["when"].as_str(), history[1]["when"].as_str()), (Some("in_effect"), Some("before")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_log_says_who_did_what_to_a_price_and_why(pool: PgPool) {
    let c = Club::open(pool).await;
    c.change(&c.price, json!({ "amount": usd(12_000), "clubs": [c.club] })).await;
    let path = format!("/v1/content/{}", c.price);
    let v = c.version(&c.price).await;
    ok(at(&c.ada, v).send("POST", &format!("{path}/ask"), Some(json!({ "note": "For the new pool." }))).await);
    let v = c.version(&c.price).await;
    ok(at(&c.ben, v).send("POST", &format!("{path}/answer"), Some(json!({ "approved": false, "note": "Too much at once." }))).await);
    c.change(&c.price, json!({ "amount": usd(11_000) })).await;
    c.approve(&c.price).await;
    ok(c.publish(&c.price, None).await);

    // Two that go out together say so, and one of them goes away again later.
    let (one, two) = (c.write("form", form("One", json!([]))).await, c.write("form", form("Two", json!([]))).await);
    let release = ok(c.ada.send("POST", "/v1/content/releases", Some(json!({ "name": "Spring", "add": [one, two] }))).await);
    let id = release["id"].as_str().unwrap();
    ok(at(&c.ada, release["version"].as_i64().unwrap()).send("POST", &format!("/v1/content/releases/{id}/publish"), None).await);
    c.change(&one, json!({})).await;
    let v = c.version(&one).await;
    ok(at(&c.ada, v).send("PATCH", &format!("/v1/content/{one}/draft"), Some(json!({ "retires": true }))).await);
    ok(c.publish(&one, None).await);

    let log = ok(c.ada.get("/v1/audit-log?limit=200").await);
    let last = |action: &str, about: &str| {
        let entry = log["entries"].as_array().unwrap().iter().find(|e| e["action"] == action && e["subject_id"] == about);
        entry.unwrap_or_else(|| panic!("no {action}")).clone()
    };
    for (action, by, amount, reason) in [
        ("content.review_asked", "Ada", 12_000, json!("For the new pool.")),
        ("content.sent_back", "Ben", 12_000, json!("Too much at once.")),
        ("content.approved", "Ben", 11_000, Value::Null),
        ("content.published", "Ada", 11_000, Value::Null),
    ] {
        let entry = last(action, &c.price);
        let after = &entry["after"];
        assert_eq!((&entry["actor"]["name"], &after["reason"]), (&json!(by), &reason), "{action}");
        assert_eq!((&after["amount_minor"], &after["currency"], &after["club_id"]), (&json!(amount), &json!("USD"), &json!(c.club)), "{action}");
        assert_eq!(after["part_of"], Value::Null, "{action}");
    }
    // The list has one line for both, and the two are found behind it.
    let both = ok(c.ada.get(&format!("/v1/audit-log?part_of={id}")).await);
    for form in [&one, &two] {
        let after =
            &both["entries"].as_array().unwrap().iter().find(|e| e["action"] == "content.published" && e["subject_id"] == json!(form)).unwrap()["after"];
        assert_eq!((&after["part_of"], &after["count"], &after["amount_minor"]), (&json!(id), &json!(2), &Value::Null));
    }
    assert_eq!(last("release.published", id)["after"]["count"], 2);
    assert_eq!(last("content.taken_away", &one)["after"]["title"], "One");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_plan_says_what_its_price_will_be_from_when_and_who_approves(pool: PgPool) {
    let c = Club::open(pool.clone()).await;
    // Dan approves at one club only, and this price is for every club.
    let (_, dan) = one_club(&c).await;
    let plan = format!("/v1/content/{}", c.plan);
    let priced = |read: Value| read["related"].as_array().unwrap().iter().find(|r| r["kind"] == "price").unwrap().clone();
    let names = |r: &Value| r["next"]["approvers"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(priced(ok(c.ada.get(&plan).await))["next"], Value::Null);

    c.change(&c.price, json!({ "amount": usd(12_000) })).await;
    let r = priced(ok(c.ada.get(&plan).await));
    assert_eq!((&r["live"], &r["summary"][0], &r["next"]["summary"][0]), (&json!(true), &json!("100.00 USD"), &json!("120.00 USD")));
    assert_eq!((&r["next"]["status"], &r["next"]["starts_on"], names(&r)), (&json!("writing"), &Value::Null, vec!["Ben".to_string()]));
    let key = with_key(&c.app, auth::PERMISSIONS).await;
    assert_eq!(priced(ok(key.get(&plan).await))["next"]["approvers"], Value::Null);
    // Narrowing the draft does not make it theirs: today the price is for every club.
    let v = c.version(&c.price).await;
    ok(at(&c.ada, v).send("PATCH", &format!("/v1/content/{}/draft", c.price), Some(json!({ "values": { "clubs": [c.club] } }))).await);
    assert_eq!(names(&priced(dan.get(&plan).await.body)), ["Ben"]);
    // A price for that club alone is.
    let own = c.write("price", json!({ "product": c.plan, "amount": usd(9_000), "clubs": [c.club] })).await;
    let read = ok(c.ada.get(&plan).await);
    let new = read["related"].as_array().unwrap().iter().find(|r| r["id"] == json!(own)).unwrap();
    assert_eq!((&new["live"], names(new).len()), (&json!(false), 2));
    assert!(names(new).contains(&"Ben".to_string()));

    // A release gives it a day.
    let day = c.today().await + Days::new(20);
    let release = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.release (id, name, starts_on, created_by) VALUES ($1, 'Spring', $2, '{\"kind\": \"staff\", \"name\": \"Ada\"}')")
        .bind(release)
        .bind(day)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE catalog.draft SET release_id = $1 WHERE item_id = $2::uuid").bind(release).bind(&c.price).execute(&pool).await.unwrap();
    let r = priced(ok(c.ada.get(&plan).await));
    assert_eq!((&r["next"]["starts_on"], &r["next"]["release"]), (&json!(day), &json!("Spring")));
    sqlx::query("UPDATE catalog.draft SET release_id = NULL WHERE item_id = $1::uuid").bind(&c.price).execute(&pool).await.unwrap();

    c.change(&c.price, json!({ "clubs": [] })).await;
    c.approve(&c.price).await;
    let r = priced(ok(c.ada.get(&plan).await));
    assert_eq!((&r["next"]["status"], &r["next"]["approvers"]), (&json!("approved"), &Value::Null));
    ok(c.publish(&c.price, Some(day)).await);
    let r = priced(ok(c.ada.get(&plan).await));
    assert_eq!((&r["live"], &r["next"]["status"], &r["next"]["starts_on"]), (&json!(true), &Value::Null, &json!(day)));
    assert_eq!((&r["summary"][0], &r["next"]["summary"][0]), (&json!("100.00 USD"), &json!("120.00 USD")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_approval_is_for_one_revision_by_somebody_else(pool: PgPool) {
    let c = Club::open(pool.clone()).await;
    let draft = format!("/v1/content/{}/draft", c.price);
    let answer = format!("/v1/content/{}/answer", c.price);
    c.change(&c.price, json!({ "amount": usd(12_000) })).await;
    let v = c.version(&c.price).await;
    let yes = Some(json!({ "approved": true }));
    refused(&at(&c.ada, v).send("POST", &answer, yes.clone()).await, 403, "You wrote part of this");
    refused(&at(&c.ben, v).send("POST", &answer, Some(json!({ "approved": false }))).await, 422, "Say what should change.");
    let key = with_key(&c.app, auth::PERMISSIONS).await;
    refused(&at(&key, v).send("POST", &answer, yes.clone()).await, 403, "A person has to look at this.");
    ok(at(&c.ben, v).send("POST", &answer, yes.clone()).await);

    // Changed after it was approved: the approval was for the words as they were.
    ok(at(&c.ada, v).send("PATCH", &draft, Some(json!({ "values": { "amount": usd(99_000) } }))).await);
    refused(&c.publish(&c.price, None).await, 409, "changed after it was approved");
    refused(&at(&c.ben, v).send("POST", &answer, yes.clone()).await, 412, "");
    // Back to the approved words is still another revision.
    ok(at(&c.ada, v + 1).send("PATCH", &draft, Some(json!({ "values": { "amount": usd(12_000) } }))).await);
    refused(&c.publish(&c.price, None).await, 409, "changed after it was approved");
    // Somebody who helped to write it cannot approve it either.
    ok(at(&c.ben, v + 2).send("PATCH", &draft, Some(json!({ "values": { "amount": usd(12_100) } }))).await);
    refused(&at(&c.ben, v + 3).send("POST", &answer, yes.clone()).await, 403, "You wrote part of this");
    let cleo = staff(&c.app, "Cleo").await;
    ok(at(&cleo, v + 3).send("POST", &answer, Some(json!({ "approved": false, "note": "One hundred less." }))).await);
    assert_eq!(ok(c.ada.get(&format!("/v1/content/{}", c.price)).await)["draft"]["status"], "sent_back");
    // The last word counts.
    ok(at(&cleo, v + 3).send("POST", &answer, yes.clone()).await);
    ok(at(&cleo, v + 3).send("POST", &answer, Some(json!({ "approved": false, "note": "No, wait." }))).await);
    refused(&c.publish(&c.price, None).await, 409, "A second person");

    // And the database holds the same line for whoever goes around the program.
    let sql = "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
               SELECT gen_random_uuid(), item_id, 9, title, body, clubs, starts_on, 'harbor', written_by, published_by FROM catalog.version WHERE origin = 'harbor' LIMIT 1";
    assert!(sqlx::query(sql).execute(&pool).await.is_err());
    for sql in
        ["UPDATE catalog.version SET title = 'x'", "DELETE FROM catalog.version", "UPDATE catalog.approval SET approved = true", "DELETE FROM catalog.approval"]
    {
        assert!(sqlx::query(sql).execute(&pool).await.unwrap_err().to_string().contains("only added to"), "{sql}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_people_on_one_draft_never_write_over_each_other(pool: PgPool) {
    let c = Club::open(pool).await;
    let id = c.write("form", json!({ "name": "Pool party" })).await;
    let path = format!("/v1/content/{id}/draft");
    let saves = (0..12).map(|n| {
        let (who, path) = (at(if n % 2 == 0 { &c.ada } else { &c.ben }, 1), path.clone());
        tokio::spawn(async move { who.send("PATCH", &path, Some(json!({ "values": { "name": format!("Title {n}") } }))).await.status.as_u16() })
    });
    let mut answers = Vec::new();
    for s in saves.collect::<Vec<_>>() {
        answers.push(s.await.unwrap());
    }
    answers.sort();
    assert_eq!(answers, [vec![200], vec![412; 11]].concat());
    assert_eq!(c.version(&id).await, 2);
    refused(&c.ada.send("PATCH", &path, Some(json!({ "values": {} }))).await, 428, "");
    // Saving the same words again is not a change.
    let title = ok(c.ada.get(&format!("/v1/content/{id}")).await)["draft"]["values"]["name"].clone();
    ok(at(&c.ada, 2).send("PATCH", &path, Some(json!({ "values": { "name": title } }))).await);
    assert_eq!(c.version(&id).await, 2);
    // Only the fields that were sent change, and null clears one.
    ok(at(&c.ben, 2).send("PATCH", &path, Some(json!({ "values": { "intro": "Bring a towel." } }))).await);
    let now = ok(at(&c.ada, 3).send("PATCH", &path, Some(json!({ "values": { "name": null } }))).await);
    assert_eq!((&now["draft"]["values"], &now["draft"]["writers"].as_array().unwrap().len()), (&json!({ "intro": "Bring a towel." }), &2));
    assert_eq!(now["draft"]["problems"][0], json!({ "field": "name", "message": "This is needed." }));
    refused(&at(&c.ada, 4).send("PATCH", &path, Some(json!({ "values": { "name": 5 } }))).await, 422, "This is not text.");
    refused(&at(&c.ada, 4).send("PATCH", &path, Some(json!({ "values": { "html": "<b>" } }))).await, 422, "There is no such field.");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_draft_is_published_once_however_many_press(pool: PgPool) {
    let c = Club::open(pool).await;
    c.change(&c.price, json!({ "amount": usd(12_000) })).await;
    c.approve(&c.price).await;
    let v = c.version(&c.price).await;
    let presses = (0..10).map(|n| {
        let (who, path) = (at(if n % 2 == 0 { &c.ada } else { &c.ben }, v), format!("/v1/content/{}/publish", c.price));
        tokio::spawn(async move { who.send("POST", &path, Some(json!({}))).await.status.as_u16() })
    });
    let mut answers = Vec::new();
    for p in presses.collect::<Vec<_>>() {
        answers.push(p.await.unwrap());
    }
    answers.sort();
    assert_eq!(answers, [vec![200], vec![409; 9]].concat());
    assert_eq!(c.number("SELECT max(number)::bigint FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id WHERE i.kind = 'price'").await, 2);
    // One for the first price, one for this one: each said once for the one club.
    assert_eq!(c.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'content.in_effect'").await, 2);

    // The same press sent again, with its key, gets the same answer.
    c.change(&c.price, json!({ "amount": usd(13_000) })).await;
    c.approve(&c.price).await;
    let me = at(&c.ada, c.version(&c.price).await).with("idempotency-key", "press-1");
    let path = format!("/v1/content/{}/publish", c.price);
    let (one, two) = (me.send("POST", &path, Some(json!({}))).await, me.send("POST", &path, Some(json!({}))).await);
    assert_eq!((one.status, &one.body), (two.status, &two.body));
    assert_eq!(one.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_check_names_the_record_and_what_to_do(pool: PgPool) {
    let c = Club::open(pool).await;
    let id = c.write("plan", json!({ "name": "Night Owl" })).await;
    c.change(&id, json!({ "billing_cadence": null })).await;
    let found = ok(c.ada.send("POST", &format!("/v1/content/{id}/check"), Some(json!({}))).await);
    assert_eq!(found["ready"], false);
    let codes: Vec<(&str, &str)> = found["found"].as_array().unwrap().iter().map(|f| (f["code"].as_str().unwrap(), f["message"].as_str().unwrap())).collect();
    assert!(codes.contains(&("no_price", "There is no price at Tidewater North.")), "{codes:?}");
    assert!(codes.contains(&("not_finished", "Paid: This is needed.")), "{codes:?}");
    assert!(codes.contains(&("needs_approval", "A second person has to approve this first.")), "{codes:?}");
    assert!(found["found"].as_array().unwrap().iter().all(|f| f["id"] == json!(id)));

    // A price for something that is not published does not go out alone.
    c.change(&id, json!({ "billing_cadence": "monthly", "people_covered": 1 })).await;
    let price =
        ok(c.ada.send("POST", "/v1/content", Some(json!({ "kind": "price", "values": { "product": id, "amount": usd(5_000) }, "goes_with": id }))).await);
    let price = price["id"].as_str().unwrap();
    let release = ok(c.ada.get(&format!("/v1/content/{id}")).await)["draft"]["release"]["id"].as_str().unwrap().to_string();
    c.approve(&id).await;
    refused(&c.publish(&id, None).await, 409, "goes out with the release Night Owl");
    let path = format!("/v1/content/releases/{release}");
    let half = ok(c.ada.get(&path).await);
    assert_eq!((half["ready"].as_bool(), half["items"].as_array().unwrap().len()), (Some(false), 2));
    // All of it or nothing.
    refused(&at(&c.ada, half["version"].as_i64().unwrap()).send("POST", &format!("{path}/publish"), None).await, 409, "A second person");
    assert_eq!(c.number("SELECT count(*) FROM catalog.plan").await, 1);
    c.approve(price).await;
    let went = ok(at(&c.ada, half["version"].as_i64().unwrap()).send("POST", &format!("{path}/publish"), None).await);
    assert_eq!((went["published_by"]["name"].as_str(), went["items"].as_array().unwrap().len()), (Some("Ada"), 2));
    // The plan is there for memberships to point at.
    assert_eq!(c.number("SELECT count(*) FROM catalog.plan WHERE name = 'Night Owl' AND billing_cadence = 'monthly'").await, 1);
    refused(&at(&c.ada, 2).send("POST", &format!("{path}/publish"), None).await, 409, "has gone out");

    // Taking the only price away leaves the plan with none.
    c.change(price, json!({})).await;
    let v = c.version(price).await;
    ok(at(&c.ada, v).send("PATCH", &format!("/v1/content/{price}/draft"), Some(json!({ "retires": true }))).await);
    c.approve(price).await;
    refused(&c.publish(price, None).await, 409, "Night Owl: There is no price at Tidewater North.");
    // A second price for the same club and days would be a coin toss.
    let second = c.write("price", json!({ "product": id, "amount": usd(6_000) })).await;
    c.approve(&second).await;
    refused(&c.publish(&second, None).await, 409, "already has a price for the same club and days");
    let euro = c.write("price", json!({ "product": id, "amount": { "amount_minor": 1, "currency": "EUR" }, "starts_on": "2040-01-01" })).await;
    c.approve(&euro).await;
    refused(&c.publish(&euro, None).await, 409, "do not all use EUR");
}

/// These two clubs never share a day. A plan that began today at the first is a day away at the second.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_for_a_club_further_west_starts_with_the_plan_it_is_for(pool: PgPool) {
    let c = Club::open(pool.clone()).await;
    sqlx::query("UPDATE platform.club SET time_zone = 'Pacific/Kiritimati'").execute(&pool).await.unwrap();
    let plan = c.write("plan", json!({ "name": "Night Owl", "billing_cadence": "monthly", "people_covered": 1 })).await;
    let price = json!({ "kind": "price", "values": { "product": plan, "clubs": [c.club], "amount": usd(5_000) }, "goes_with": plan });
    let price = ok(c.ada.send("POST", "/v1/content", Some(price)).await)["id"].as_str().unwrap().to_string();
    let release = ok(c.ada.get(&format!("/v1/content/{plan}")).await)["draft"]["release"]["id"].as_str().unwrap().to_string();
    c.approve(&plan).await;
    c.approve(&price).await;
    let path = format!("/v1/content/releases/{release}");
    let version = ok(c.ada.get(&path).await)["version"].as_i64().unwrap();
    ok(at(&c.ada, version).send("POST", &format!("{path}/publish"), None).await);
    let began = c.today().await;

    let west = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater West', 'Pacific/Pago_Pago', 'USD', 'US')")
        .bind(west)
        .execute(&pool)
        .await
        .unwrap();
    let own = c.write("price", json!({ "product": plan, "clubs": [west], "amount": usd(9_900) })).await;
    c.approve(&own).await;
    let there = catalog::today(&mut pool.acquire().await.unwrap(), west).await.unwrap();
    assert!(there < began);
    // Somebody who names a day before the plan is told which day to take.
    refused(&c.publish(&own, Some(there)).await, 409, &format!("counts from {began}"));
    let looked = ok(c.ada.send("POST", &format!("/v1/content/{own}/check"), Some(json!({}))).await);
    assert_eq!((&looked["ready"], &looked["starts_on"]), (&json!(true), &json!(began)), "{looked}");
    ok(c.publish(&own, None).await);
    let mut db = pool.acquire().await.unwrap();
    let costs = catalog::price_for(&mut db, plan.parse().unwrap(), west, None, began).await.unwrap();
    assert_eq!(costs.map(|p| p.amount_minor), Some(9_900));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_later_date_counts_from_that_date_and_can_be_called_off(pool: PgPool) {
    let c = Club::open(pool.clone()).await;
    let today = c.today().await;
    let then = today + Days::new(20);
    c.change(&c.price, json!({ "amount": usd(15_000) })).await;
    c.approve(&c.price).await;
    refused(&c.publish(&c.price, Some(today - Days::new(1))).await, 422, "This day is over.");
    let out = ok(c.publish(&c.price, Some(then)).await);
    assert_eq!((c.costs(today).await, c.costs(then - Days::new(1)).await, c.costs(then).await), (Some(10_000), Some(10_000), Some(15_000)));
    let events = "SELECT count(*) FROM platform.outbox_event WHERE type = 'content.in_effect'";
    let before = c.number(events).await;
    assert_eq!((content::arrive(&crate::common::program(&c.app).await).await.unwrap(), c.number(events).await), (0, before));
    let coming = ok(c.ada.get(&format!("/v1/content/calendar?from={then}&to={}", then + Days::new(1))).await);
    assert_eq!(
        (coming[0]["what"].as_str(), coming[0]["on"].as_str(), coming[0]["title"].as_str()),
        (Some("starts"), Some(then.to_string().as_str()), Some("One Club"))
    );

    let call = format!("/v1/content/{}/call-off", c.price);
    let live = json!({ "version_id": out["live"]["version_id"] });
    refused(&c.ada.send("POST", &call, Some(live)).await, 409, "in effect already");
    let later = json!({ "version_id": out["later"][0]["version_id"] });
    ok(c.ada.send("POST", &call, Some(later.clone())).await);
    ok(c.ada.send("POST", &call, Some(later)).await);
    assert_eq!(c.costs(then).await, Some(10_000));
    let history = ok(c.ada.get(&format!("/v1/content/{}/history", c.price)).await);
    assert_eq!(history[0]["when"], "called_off");
    assert_eq!(c.number("SELECT count(*) FROM catalog.due").await, 0);

    // The day has come: said once, however many look at the same moment.
    c.change(&c.price, json!({ "amount": usd(16_000) })).await;
    c.approve(&c.price).await;
    ok(c.publish(&c.price, Some(then)).await);
    sqlx::query("UPDATE catalog.due SET starts_on = $1").bind(today).execute(&pool).await.unwrap();
    let all = (0..8).map(|_| {
        let app = c.app.clone();
        tokio::spawn(async move { content::arrive(&crate::common::program(&app).await).await.unwrap() })
    });
    let mut said = 0;
    for a in all.collect::<Vec<_>>() {
        said += a.await.unwrap();
    }
    assert_eq!((said, c.number(events).await), (1, before + 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_earlier_version_comes_back_as_a_new_one(pool: PgPool) {
    let c = Club::open(pool).await;
    let id = c.write("form", form("Hours", json!([]))).await;
    let first = ok(c.publish(&id, None).await)["live"]["version_id"].clone();
    c.change(&id, json!({ "name": "Opening hours" })).await;
    ok(c.publish(&id, None).await);
    let restore = format!("/v1/content/{id}/restore");
    let back = ok(c.ada.send("POST", &restore, Some(json!({ "version_id": first }))).await);
    assert_eq!(
        (&back["draft"]["values"]["name"], &back["live"]["values"]["name"], &back["draft"]["restored_from"]),
        (&json!("Hours"), &json!("Opening hours"), &json!(1))
    );
    // It does not take the place of what somebody is writing without being told to.
    refused(&c.ben.send("POST", &restore, Some(json!({ "version_id": first }))).await, 409, "Somebody is working on a draft");
    ok(c.ben.send("POST", &restore, Some(json!({ "version_id": first, "replaces_draft": 1 }))).await);
    let out = ok(c.publish(&id, None).await);
    assert_eq!((&out["live"]["number"], &out["live"]["restored_from"], &out["live"]["values"]["name"]), (&json!(3), &json!(1), &json!("Hours")));
    assert_eq!(ok(c.ada.get(&format!("/v1/content/{id}/history")).await).as_array().unwrap().len(), 3);
    refused(&c.ada.send("POST", &format!("/v1/content/{}/restore", c.price), Some(json!({ "version_id": first }))).await, 404, "");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_and_the_editor_change_the_same_plan(pool: PgPool) {
    let c = Club::open(pool.clone()).await;
    let id = c.plan.to_string();
    // The import is the first version, and has been so for as long as anybody knows.
    let start = ok(c.ada.get(&format!("/v1/content/{id}")).await);
    assert_eq!((start["live"]["origin"].as_str(), &start["live"]["starts_on"]), (Some("import"), &Value::Null));
    c.change(&id, json!({ "description": "Yours, every day." })).await;
    let load = |text: &'static str| {
        let app = c.app.clone();
        async move { run_folder(&app, &folder(&[("plans", text)]), "again", true, &actor()).await.unwrap() }
    };
    load("id,name,description,billing_cadence,commitment_months,notice_days,people_covered\nL1,One Club Plus,Your home club.,monthly,,30,1\n").await;
    let now = ok(c.ada.get(&format!("/v1/content/{id}")).await);
    assert_eq!((now["live"]["title"].as_str(), now["draft"]["outdated"].as_bool()), (Some("One Club Plus"), Some(true)));
    c.approve(&id).await;
    refused(&c.publish(&id, None).await, 409, "An import changed this record");
    // Saving again says it was seen, and is a new revision to approve.
    let v = c.version(&id).await;
    ok(at(&c.ada, v).send("PATCH", &format!("/v1/content/{id}/draft"), Some(json!({ "values": { "name": "One Club Plus" } }))).await);
    c.approve(&id).await;
    ok(c.publish(&id, None).await);
    let plan: (String, Option<String>) = sqlx::query_as("SELECT name, description FROM catalog.plan").fetch_one(&pool).await.unwrap();
    assert_eq!(plan, ("One Club Plus".into(), Some("Yours, every day.".into())));
    let (files, _) = export::folder(&pool).await.unwrap();
    assert!(String::from_utf8_lossy(&files["plans.csv"]).contains("One Club Plus,\"Yours, every day.\",monthly,,30,1"));
    // The same file again leaves what was changed in Harbor alone, and makes no version.
    let versions = c.number("SELECT count(*) FROM catalog.version").await;
    run_folder(&c.app, &files, "own", false, &actor()).await.unwrap();
    assert_eq!(c.number("SELECT count(*) FROM catalog.version").await, versions);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_website_reads_what_is_published_and_nothing_else(pool: PgPool) {
    let c = Club::open(pool).await;
    let site = with_key(&c.app, &["content.read"]).await;
    let page = json!({ "name": "Swim <school>", "clubs": [c.club], "about": [{ "type": "text", "text": [{ "text": "Dive & <b>swim</b>" }] }] });
    let page = c.write("club_details", page).await;
    let offer = json!({ "name": "Secret", "change": "percent", "percent": 50, "products": [c.plan], "code": "HUSH" });
    c.out("offer", offer, None).await;
    c.change(&c.plan.to_string(), json!({ "staff_note": "Never say this." })).await;
    c.approve(&c.plan.to_string()).await;
    ok(c.publish(&c.plan.to_string(), None).await);
    // A key for a website sees no draft, not even that there is one.
    for path in [
        "/v1/content".to_string(),
        format!("/v1/content/{page}"),
        format!("/v1/content/{page}/history"),
        "/v1/content/reviews".into(),
        "/v1/content/images".into(),
    ] {
        assert_eq!(site.get(&path).await.status, 403, "{path}");
    }
    assert_eq!(site.get(&format!("/v1/published/{page}")).await.status, 404);
    assert_eq!(with_key(&c.app, &["people.read"]).await.get("/v1/published").await.status, 403);
    let all = site.get("/v1/published").await;
    let text = all.body.to_string();
    assert!(!text.contains("HUSH") && !text.contains("Never say this") && !text.contains("Swim") && !text.contains("\"4000\""), "{text}");
    // The plan, and the rules for freezing and leaving that every club begins with.
    let rules =
        all.body["records"].as_array().unwrap().iter().filter(|r| ["freeze_kind", "freeze_policy", "cancel_policy"].contains(&r["kind"].as_str().unwrap()));
    let rules = rules.count();
    assert_eq!((rules, all.body["records"].as_array().unwrap().len()), (5, 6), "{text}");

    let tag = all.headers["etag"].to_str().unwrap().to_string();
    assert!(all.headers["cache-control"].to_str().unwrap().starts_with("public, max-age="));
    let again = Client { app: site.app.clone(), headers: site.headers.clone() }.with("if-none-match", &tag);
    let same = again.get("/v1/published").await;
    assert_eq!((same.status.as_u16(), same.bytes.len()), (304, 0));
    ok(c.publish(&page, None).await);
    let fresh = again.get("/v1/published").await;
    assert_eq!((fresh.status.as_u16(), fresh.body["records"].as_array().unwrap().len()), (200, 7));
    let one = ok(site.get("/v1/published?kind=club_details").await);
    assert_eq!(one["records"][0]["html"]["about"], "<p>Dive &amp; &lt;b&gt;swim&lt;/b&gt;</p>");
    // Asked for one club, a plan comes with what it costs there.
    let sold = ok(site.get(&format!("/v1/published/{}?club_id={}", c.plan, c.club)).await);
    assert_eq!((&sold["price"]["amount_minor"], &sold["values"]["staff_note"]), (&json!(10_000), &Value::Null));
    refused(&site.get("/v1/published?after=0190a000-0000-7000-8000-000000000000").await, 422, "");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_preview_shows_the_price_for_somebody_before_it_counts(pool: PgPool) {
    let c = Club::open(pool.clone()).await;
    let ada: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ada'").fetch_one(&pool).await.unwrap();
    let offer = c.write("offer", json!({ "name": "Grown up", "change": "percent", "percent": 10, "products": [c.plan], "min_age": 40 })).await;
    let ask = |person: Option<Uuid>, values: Value| json!({ "club_id": c.club, "person_id": person, "on": "2030-05-01", "values": values });
    let path = format!("/v1/content/{offer}/preview");
    let seen = ok(c.ada.send("POST", &path, Some(ask(Some(ada), json!({})))).await);
    assert_eq!((&seen["sold"]["now"]["amount_minor"], &seen["sold"]["then"]["amount_minor"]), (&json!(10_000), &json!(9_000)));
    assert_eq!(seen["sold"]["then"]["lines"][1]["what"], "Grown up");
    // What is typed and not saved counts too, and nothing is kept.
    let typed = ok(c.ada.send("POST", &path, Some(ask(Some(ada), json!({ "percent": 50 })))).await);
    assert_eq!(typed["sold"]["then"]["amount_minor"], 5_000);
    assert_eq!(c.version(&offer).await, 1);
    // With nobody chosen it is seen by somebody who gets it, and somebody too young does not.
    let anyone = ok(c.ada.send("POST", &path, Some(ask(None, json!({})))).await);
    assert_eq!(anyone["sold"]["then"]["amount_minor"], 9_000);
    let young = ok(c.ada.send("POST", &path, Some(ask(Some(ada), json!({ "min_age": 100 })))).await);
    assert_eq!(young["sold"]["then"]["amount_minor"], 10_000);
    assert_eq!(c.costs(day()).await, Some(10_000));
    // Whom it is for is not for everybody to look up.
    let writer = with_key(&c.app, &["content.write"]).await;
    refused(&writer.send("POST", &path, Some(ask(Some(ada), json!({})))).await, 403, "people.read");
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(width, height, image::Rgb([12, 90, 90])).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

async fn put(who: &Client, path: &str, bytes: &[u8]) -> u16 {
    use tower::ServiceExt;
    let mut r = axum::http::Request::builder().method("PUT").uri(path);
    for (n, v) in &who.headers {
        r = r.header(n, v);
    }
    harbor::app::router(crate::common::program(&who.app).await)
        .oneshot(r.body(axum::body::Body::from(bytes.to_vec())).unwrap())
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_image_is_looked_at_and_shown_only_once_published(pool: PgPool) {
    let c = Club::open(pool).await;
    let add =
        async |name: &str, size: usize, alt: &str| c.ada.send("POST", "/v1/content/images", Some(json!({ "name": name, "size": size, "alt": alt }))).await;
    refused(&add("a.png", 100, " ").await, 422, "Say what the image shows");
    refused(&add("a.png", 15_000_001, "Pool").await, 422, "up to 15 MB");
    // Called a picture, and is not one.
    let page = b"<svg onload=alert(1)>";
    let bad = ok(add("cat.png", page.len(), "A cat").await);
    assert_eq!(put(&c.ada, bad["url"].as_str().unwrap(), page).await, 204);
    let finish = |id: &Value| format!("/v1/content/images/{}/finish", id.as_str().unwrap());
    refused(&c.ada.send("POST", &finish(&bad["id"]), None).await, 422, "not an image Harbor can use");

    let bytes = png(1000, 500);
    let sent = ok(add("pool.png", bytes.len(), "The pool").await);
    refused(&c.ada.send("POST", &finish(&sent["id"]), None).await, 409, "did not arrive");
    assert_eq!(put(&c.ada, sent["url"].as_str().unwrap(), &bytes[1..]).await, 422);
    assert_eq!(put(&c.ada, sent["url"].as_str().unwrap(), &bytes).await, 204);
    let kept = ok(c.ada.send("POST", &finish(&sent["id"]), None).await);
    assert_eq!(kept, ok(c.ada.send("POST", &finish(&sent["id"]), None).await));
    assert_eq!(kept["sizes"].as_array().unwrap().iter().map(|s| s["width"].as_i64().unwrap()).collect::<Vec<_>>(), [320, 800, 1000]);

    let open = format!("/v1/published/images/{}/800", sent["id"].as_str().unwrap());
    let guest = Client::new(&c.app);
    assert_eq!(guest.get(&open).await.status, 404);
    let shows = c.write("club_details", json!({ "name": "Harbour", "clubs": [c.club], "image": sent["id"] })).await;
    assert_eq!(guest.get(&open).await.status, 404);
    ok(c.publish(&shows, None).await);
    let seen = guest.get(&open).await;
    assert_eq!((seen.status.as_u16(), seen.headers["content-type"].to_str().unwrap()), (200, "image/jpeg"));
    let library = ok(c.ada.get("/v1/content/images").await);
    assert_eq!((&library["images"][0]["used"], &library["largest"]), (&json!(1), &json!(15_000_000)));
    // An image that never arrived cannot be published.
    c.change(&shows, json!({ "image": bad["id"] })).await;
    refused(&c.publish(&shows, None).await, 409, "This image did not arrive");
    // Where to send it is told once.
    let twice = Client { app: c.app.clone(), headers: c.ada.headers.clone() }.with("idempotency-key", "one image");
    let ask = json!({ "name": "twice.png", "size": 100, "alt": "The pool" });
    let (first, repeat) =
        (ok(twice.send("POST", "/v1/content/images", Some(ask.clone())).await), ok(twice.send("POST", "/v1/content/images", Some(ask)).await));
    assert!(first["url"].is_string());
    assert_eq!((&repeat["id"], &repeat["url"], &repeat["shown_once"]), (&first["id"], &Value::Null, &json!(true)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_plan_can_go_and_whoever_has_it_keeps_it(pool: PgPool) {
    let c = Club::open(pool).await;
    let plan = c.plan.to_string();
    c.change(&plan, json!({})).await;
    let v = c.version(&plan).await;
    ok(at(&c.ada, v).send("PATCH", &format!("/v1/content/{plan}/draft"), Some(json!({ "retires": true }))).await);
    c.approve(&plan).await;
    ok(c.publish(&plan, None).await);
    assert_eq!(c.number("SELECT count(*) FROM catalog.plan").await, 1);
    assert_eq!(ok(c.ada.get("/v1/content?state=gone").await)["items"][0]["title"], "One Club");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_demo_could_have_been_published_by_hand(pool: PgPool) {
    let app = app(pool.clone());
    run_folder(&app, &demo::tidewater(40, false, day()), "demo", false, &actor()).await.unwrap();
    content::demo::tidewater(&app).await.unwrap();
    let count = "SELECT count(*) FROM catalog.version";
    let n: i64 = sqlx::query_scalar(count).fetch_one(&pool).await.unwrap();
    content::demo::tidewater(&app).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>(count).fetch_one(&pool).await.unwrap(), n);
    let ada = staff(&app, "Ada").await;
    let list = ok(ada.get("/v1/content?limit=500").await);
    assert_eq!(list["counts"].as_object().unwrap().len(), 13, "{}", list["counts"]);
    // Begin a change to each and check it: only the second person may be missing.
    for i in list["items"].as_array().unwrap().iter().filter(|i| i["draft"].is_null() && i["live"] == json!(true)) {
        let path = format!("/v1/content/{}", i["id"].as_str().unwrap());
        ok(ada.send("POST", &format!("{path}/draft"), None).await);
        let checked = ok(ada.send("POST", &format!("{path}/check"), Some(json!({}))).await);
        let odd: Vec<&Value> = checked["found"].as_array().unwrap().iter().filter(|f| f["stops"] == json!(true) && f["code"] != "needs_approval").collect();
        assert!(odd.is_empty(), "{odd:?}");
    }
    let mut db = pool.acquire().await.unwrap();
    let one: Uuid = sqlx::query_scalar("SELECT id FROM catalog.plan WHERE name = 'One Club'").fetch_one(&mut *db).await.unwrap();
    for (club, amount) in [("Tidewater Harbour", 12_900), ("Tidewater Foundry", 9_900)] {
        let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = $1").bind(club).fetch_one(&mut *db).await.unwrap();
        assert_eq!(catalog::price_for(&mut db, one, club, None, day()).await.unwrap().unwrap().amount_minor, amount);
        let rules = catalog::rules(&mut db, club, day()).await.unwrap();
        // One for each kind of freeze, and one for leaving.
        assert_eq!(rules.rules(one).len(), 3);
        assert_eq!(catalog::entitlements(&mut db, one, club, day()).await.unwrap().len(), 1);
    }
    let waiting = ok(ada.get("/v1/content/reviews").await);
    assert_eq!(waiting.as_array().unwrap().len(), 2);
}

/// A second club, and somebody who writes and publishes at the first one only.
async fn one_club(c: &Club) -> (Uuid, Browser) {
    let south = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater South', 'America/New_York', 'USD', 'US')")
        .bind(south)
        .execute(&c.app.pool)
        .await
        .unwrap();
    let at = Some(vec![c.club]);
    (south, Browser::staff(&c.app, "dan@example.com", &[("Content editor", at.clone()), ("Content approver", at)]).await)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_editor_of_one_club_keeps_to_that_club(pool: PgPool) {
    let c = Club::open(pool).await;
    let (south, dan) = one_club(&c).await;
    let everyone = c.out("form", form("For everyone", json!([])), None).await;
    let theirs = c.out("form", form("South only", json!([south])), None).await;
    let both = c.out("form", form("Two clubs", json!([c.club, south])), None).await;

    // Their own, from the first word to the website.
    let made = dan
        .post("/v1/content", json!({ "kind": "form", "values": { "name": "North only", "questions": [{ "question": "Can you swim?", "answer": "yes_no" }] } }))
        .await;
    assert_eq!((made.status.as_u16(), &made.body["draft"]["values"]["clubs"]), (201, &json!([c.club])), "{}", made.body);
    let own = made.body["id"].as_str().unwrap().to_string();
    let out = dan.send("POST", &format!("/v1/content/{own}/publish"), Some(1), Some(json!({}))).await;
    assert_eq!(out.status, 200, "{}", out.body);

    // What every club shows, or one more club, they read and leave as it is.
    for id in [&everyone, &both] {
        let read = dan.get(&format!("/v1/content/{id}")).await;
        assert_eq!((read.status.as_u16(), &read.body["may"]["write"], &read.body["may"]["publish"]), (200, &json!(false), &json!(false)));
        assert_eq!(dan.post(&format!("/v1/content/{id}/draft"), json!({})).await.status, 403);
    }
    for clubs in [json!([south]), json!([c.club, south])] {
        assert_eq!(dan.post("/v1/content", json!({ "kind": "form", "values": form("X", clubs) })).await.status, 403);
    }
    // Nor do they take it over once somebody has narrowed the draft of it to their club.
    c.change(&everyone, json!({ "clubs": [c.club] })).await;
    let v = Some(c.version(&everyone).await);
    assert_eq!(dan.send("PATCH", &format!("/v1/content/{everyone}/draft"), v, Some(json!({ "values": { "name": "Mine" } }))).await.status, 403);
    assert_eq!(dan.send("POST", &format!("/v1/content/{everyone}/publish"), v, Some(json!({}))).await.status, 403);

    // A record of another club gets the very answer of one that does not exist.
    c.change(&theirs, json!({ "name": "South again" })).await;
    let live: Uuid = sqlx::query_scalar("SELECT id FROM catalog.version WHERE item_id = $1::uuid").bind(&theirs).fetch_one(&c.app.pool).await.unwrap();
    let version = json!({ "version_id": live });
    for (method, end, body) in [
        ("GET", "", None),
        ("GET", "/history", None),
        ("POST", "/check", Some(json!({}))),
        ("POST", "/preview", Some(json!({ "club_id": c.club }))),
        ("POST", "/draft", None),
        ("PATCH", "/draft", Some(json!({}))),
        ("DELETE", "/draft", None),
        ("POST", "/ask", Some(json!({}))),
        ("POST", "/answer", Some(json!({ "approved": true }))),
        ("POST", "/publish", Some(json!({}))),
        ("POST", "/restore", Some(version.clone())),
        ("POST", "/call-off", Some(version.clone())),
    ] {
        let ask = async |id: &str| dan.send(method, &format!("/v1/content/{id}{end}"), Some(1), body.clone()).await;
        let (there, nowhere) = (ask(&theirs).await, ask("0190a000-0000-7000-8000-000000000000").await);
        assert_eq!((there.status.as_u16(), &there.body), (404, &nowhere.body), "{method} {end}");
    }
    let list = dan.get("/v1/content?kind=form").await.body;
    let titles: Vec<&str> = list["items"].as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap()).collect();
    assert_eq!((titles, &list["counts"]["form"]), (vec!["For everyone", "North only", "Two clubs"], &json!(3)));
    assert_eq!(dan.post(&format!("/v1/content/{own}/preview"), json!({ "club_id": south })).await.status, 403);
    // Naming it in a record of their own finds nothing either.
    let price = json!({ "kind": "price", "values": { "product": theirs, "amount": usd(100) } });
    assert_eq!(dan.post("/v1/content", price).await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_record_is_not_widened_and_the_refusal_tells_nothing(pool: PgPool) {
    let c = Club::open(pool).await;
    let (south, dan) = one_club(&c).await;
    c.out("club_details", about("South only", json!([south])), None).await;
    let own = c.out("club_details", about("Harbour", json!([c.club])), None).await;
    let nowhere = Uuid::now_v7();
    let mut refusals = Vec::new();
    let draft = format!("/v1/content/{own}/draft");
    assert_eq!(dan.post(&draft, json!({})).await.status, 200);
    for clubs in [json!([south]), json!([c.club, south]), json!([c.club, nowhere])] {
        refusals.push(dan.send("PATCH", &draft, Some(1), Some(json!({ "values": { "clubs": clubs } }))).await);
        refusals.push(dan.post("/v1/content", json!({ "kind": "club_details", "values": about("New", clubs) })).await);
    }
    let kept = dan.get(&format!("/v1/content/{own}")).await.body;
    assert_eq!((&kept["draft"]["version"], &kept["draft"]["values"]["clubs"]), (&json!(1), &json!([c.club])));
    // Every club is refused too, whether the list is empty or cleared.
    for clubs in [json!([]), json!(null)] {
        let every = dan.send("PATCH", &draft, Some(1), Some(json!({ "values": { "clubs": clubs } }))).await;
        assert_eq!(every.status, 403, "{}", every.body);
        assert!(!every.body.to_string().contains("South"), "{}", every.body);
    }
    // At their own club the record of South is not in the way, and nothing speaks of it.
    let check = dan.post(&format!("/v1/content/{own}/check"), json!({})).await.body;
    assert_eq!((&check["ready"], &check["found"]), (&json!(true), &json!([])));
    for r in &refusals {
        assert_eq!((r.status.as_u16(), &r.body), (403, &refusals[0].body));
    }
    assert_eq!(c.number("SELECT count(*) FROM catalog.item WHERE kind = 'club_details'").await, 2);

    // A draft for both clubs would run into the record of South. Only somebody who sees that one is told.
    let both = c.write("club_details", about("Two clubs", json!([c.club, south]))).await;
    let check = format!("/v1/content/{both}/check");
    let (mine, all) = (dan.post(&check, json!({})).await.body, ok(c.ada.send("POST", &check, Some(json!({}))).await));
    assert!(all.to_string().contains("South only"), "{all}");
    assert_eq!(mine["ready"], json!(false));
    assert!(mine.to_string().contains("Harbour already describes this club") && !mine.to_string().contains("South only"), "{mine}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_release_of_two_clubs_goes_out_by_somebody_who_covers_both(pool: PgPool) {
    let c = Club::open(pool).await;
    let (south, dan) = one_club(&c).await;
    let (here, there) = (c.write("form", form("North form", json!([c.club]))).await, c.write("form", form("South form", json!([south]))).await);
    let release = async |name: &str, add: Value| ok(c.ada.send("POST", "/v1/content/releases", Some(json!({ "name": name, "add": add }))).await)["id"].clone();
    let (mixed, away) = (release("Spring", json!([here, there])).await, release("Secret", json!([])).await);
    let list = dan.get("/v1/content/releases").await.body;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["name"], &list[0]["items"]), (1, &json!("Spring"), &json!(1)));
    let path = format!("/v1/content/releases/{}", mixed.as_str().unwrap());
    let seen = dan.get(&path).await.body;
    assert_eq!((seen["items"].as_array().unwrap().len(), &seen["items"][0]["title"]), (1, &json!("North form")));
    assert!(!seen.to_string().contains("South form"));
    assert_eq!(dan.get(&format!("/v1/content/releases/{}", away.as_str().unwrap())).await.status, 404);
    assert_eq!(dan.send("PATCH", &path, Some(1), Some(json!({ "name": "Mine" }))).await.status, 403);
    assert_eq!(dan.send("PATCH", &path, Some(1), Some(json!({ "add": [there] }))).await.status, 404);
    assert_eq!(dan.send("POST", &format!("{path}/publish"), Some(1), None).await.status, 403);
    assert_eq!(c.number("SELECT count(*) FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id WHERE i.kind = 'form'").await, 0);
    // They take out their own part, and that goes out alone.
    assert_eq!(dan.send("PATCH", &path, Some(1), Some(json!({ "remove": [here] }))).await.status, 200);
    assert_eq!(dan.send("POST", &format!("/v1/content/{here}/publish"), Some(1), Some(json!({}))).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_website_key_for_one_club_reads_that_club(pool: PgPool) {
    let c = Club::open(pool).await;
    let (south, _) = one_club(&c).await;
    c.out("form", form("South only", json!([south])), None).await;
    let boss = Browser::staff(&c.app, "eve@example.com", &[("Administrator", None)]).await;
    let made = boss.post("/v1/keys", json!({ "name": "Site", "permissions": ["content.read"], "clubs": [c.club] })).await;
    let site = Client::new(&c.app).with("x-api-key", made.body["key"].as_str().unwrap());
    let all = ok(site.get("/v1/published").await);
    assert!(all["records"].as_array().unwrap().iter().any(|r| r["kind"] == "plan") && !all.to_string().contains("South only"), "{all}");
    assert_eq!(site.get(&format!("/v1/published?club_id={}", c.club)).await.status, 200);
    assert_eq!(site.get(&format!("/v1/published?club_id={south}")).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_is_found_where_their_plan_works(pool: PgPool) {
    let c = Club::open(pool).await;
    let (south, _) = one_club(&c).await;
    let west = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater West', 'America/New_York', 'USD', 'US')")
        .bind(west)
        .execute(&c.app.pool)
        .await
        .unwrap();
    let ada: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ada'").fetch_one(&c.app.pool).await.unwrap();
    let (account, membership) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')")
        .bind(account)
        .bind(ada)
        .bind(c.club)
        .execute(&c.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ($1, $2, $3, $4, 'active', '2024-01-01')")
        .bind(membership)
        .bind(account)
        .bind(c.plan)
        .bind(c.club)
        .execute(&c.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO memberships.membership_person (id, membership_id, person_id, starts_on) VALUES ($1, $2, $3, '2024-01-01')")
        .bind(Uuid::now_v7())
        .bind(membership)
        .bind(ada)
        .execute(&c.app.pool)
        .await
        .unwrap();
    let desk = async |email: &str, club: Uuid| Browser::staff(&c.app, email, &[("Front desk", Some(vec![club]))]).await;
    let (at_south, at_west) = (desk("sue@example.com", south).await, desk("wes@example.com", west).await);
    let path = format!("/v1/people/{ada}");
    let finds = async |who: &Browser| (who.get(&path).await.status.as_u16(), who.get("/v1/people").await.body["count"].as_i64().unwrap());
    // Sold at every club is not the same as good at every club.
    assert_eq!((finds(&at_south).await, finds(&at_west).await), ((404, 0), (404, 0)));

    let pass = c.out("entitlement", json!({ "name": "Gym", "products": [c.plan], "clubs": [c.club, south] }), None).await;
    assert_eq!((finds(&at_south).await, finds(&at_west).await), ((200, 1), (404, 0)));
    // Only at the club they joined, and it opens no other one.
    c.change(&pass, json!({ "home_only": true })).await;
    c.approve(&pass).await;
    ok(c.publish(&pass, None).await);
    assert_eq!(finds(&at_south).await, (404, 0));
    c.change(&pass, json!({ "home_only": false, "clubs": [] })).await;
    c.approve(&pass).await;
    ok(c.publish(&pass, None).await);
    assert_eq!((finds(&at_south).await, finds(&at_west).await), ((200, 1), (200, 1)));
    // A membership that is over opens nothing.
    sqlx::query("UPDATE memberships.membership SET state = 'ended', ends_on = '2024-02-01' WHERE id = $1").bind(membership).execute(&c.app.pool).await.unwrap();
    assert_eq!(finds(&at_west).await, (404, 0));
}

/// Whether an approver may open a paper, once the step that gives papers one home ran.
async fn approver_opens_papers(pool: &PgPool, people: &str) -> bool {
    let one_home = harbor::db::MIGRATIONS.iter().find(|m| m.description == "one home").unwrap().version;
    for m in harbor::db::MIGRATIONS.iter() {
        if m.version == one_home {
            sqlx::raw_sql(sqlx::AssertSqlSafe(people.to_string())).execute(pool).await.unwrap();
        }
        sqlx::raw_sql(m.sql.clone()).execute(pool).await.unwrap();
    }
    sqlx::query_scalar("SELECT 'documents.read' = ANY(permissions) FROM platform.role WHERE name = 'Content approver'").fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrations = false)]
async fn who_approves_papers_can_open_them_in_a_new_organization(pool: PgPool) {
    assert!(approver_opens_papers(&pool, "").await);
}

#[sqlx::test(migrations = false)]
async fn a_role_people_already_have_gets_nothing_from_an_update(pool: PgPool) {
    assert!(!approver_opens_papers(&pool, "INSERT INTO platform.staff_user (id, email, name) VALUES (gen_random_uuid(), 'ada@example.com', 'Ada')").await);
}

/// Papers and messages were once written as content too. What a club wrote then is still there to read.
#[sqlx::test(migrations = false)]
async fn what_was_written_about_papers_and_messages_stays_readable(pool: PgPool) {
    let one_home = harbor::db::MIGRATIONS.iter().find(|m| m.description == "one home").unwrap().version;
    for m in harbor::db::MIGRATIONS.iter().filter(|m| m.version < one_home) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
    }
    let (paper, rule, message, club, release) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO catalog.release (id, name, created_by) VALUES ($1, 'Spring', '{}')").bind(release).execute(&pool).await.unwrap();
    let text = json!([{ "type": "text", "text": [{ "text": "I agree." }] }]);
    let written = [
        (paper, "document", "Old waiver", json!({ "name": "Old waiver", "use": "waiver", "body": text }), true),
        (rule, "requirement", "Old waiver", json!({ "document": paper, "signer": "member", "before": "entry" }), true),
        (message, "message", "Old birthday", json!({ "name": "Old birthday", "when": "birthday", "by": ["email"], "subject": "Hello", "body": text }), false),
        (club, "club_details", "New pool", json!({ "name": "New pool", "phone": "+1 303 555 0133" }), false),
    ];
    for (id, kind, title, body, live) in written {
        sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(id).bind(kind).execute(&pool).await.unwrap();
        let sql = if live {
            "INSERT INTO catalog.version (id, item_id, number, title, body, origin, written_by, published_by) VALUES ($1, $1, 1, $2, $3, 'import', '[]', '{}')"
        } else {
            "INSERT INTO catalog.draft (item_id, title, body, writers, release_id) SELECT $1, $2, $3, '[]', id FROM catalog.release"
        };
        sqlx::query(sql).bind(id).bind(title).bind(body).execute(&pool).await.unwrap();
    }
    for m in harbor::db::MIGRATIONS.iter().filter(|m| m.version >= one_home) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
    }

    let c = Club::open(pool).await;
    assert_eq!(c.number("SELECT count(*) FROM catalog.version WHERE title = 'Old waiver'").await, 2);
    assert_eq!(c.number("SELECT count(*) FROM catalog.draft WHERE title = 'Old birthday' AND release_id IS NULL").await, 1);
    assert_eq!(c.number("SELECT count(*) FROM catalog.draft WHERE title = 'New pool' AND release_id IS NOT NULL").await, 1);

    // Each opens as before, and its list is there for whoever asks for it.
    for (id, kind, title) in [(paper, "document", "Old waiver"), (rule, "requirement", "Old waiver"), (message, "message", "Old birthday")] {
        assert_eq!(ok(c.ada.get(&format!("/v1/content/{id}")).await)["kind"], kind);
        assert_eq!(ok(c.ada.get(&format!("/v1/content?kind={kind}")).await)["items"][0]["title"], title);
    }
    assert_eq!(ok(c.ada.get(&format!("/v1/content/{paper}")).await)["live"]["values"]["body"], text);
    assert_eq!(ok(c.ada.get(&format!("/v1/content/{paper}/history")).await).as_array().unwrap().len(), 1);
    // It is no part of the website any more.
    let list = ok(c.ada.get("/v1/content?limit=500").await).to_string();
    let shown = Client::new(&c.app).get(&format!("/v1/published?club_id={}", c.club)).await.body.to_string();
    assert!(list.contains("New pool") && !list.contains("Old ") && !shown.contains("Old "), "{shown}");
    // Nobody adds to it, and the answer says where to write now.
    refused(&c.ada.send("POST", "/v1/content", Some(json!({ "kind": "message", "values": {} }))).await, 409, "Members, Messages");
    for (method, id, end, body) in [
        ("POST", paper, "/draft", None),
        ("PATCH", message, "/draft", Some(json!({ "values": { "name": "X" } }))),
        ("DELETE", message, "/draft", None),
        ("POST", message, "/ask", Some(json!({}))),
        ("POST", message, "/answer", Some(json!({ "approved": true }))),
        ("POST", message, "/publish", Some(json!({}))),
    ] {
        let words = if id == paper { "Members, Signatures" } else { "Members, Messages" };
        refused(&at(&c.ben, 1).send(method, &format!("/v1/content/{id}{end}"), body).await, 409, words);
    }
    let r = c.ada.send("POST", &format!("/v1/content/{paper}/restore"), Some(json!({ "version_id": paper }))).await;
    refused(&r, 409, "Members, Signatures");
}

/// What somebody wrote before pages and news were taken out can still be read in the database, and so in every copy.
#[sqlx::test(migrations = false)]
async fn pages_and_news_from_before_are_kept_to_be_read(pool: PgPool) {
    let earlier: Vec<_> = harbor::db::MIGRATIONS.iter().filter(|m| m.version < 71).cloned().collect();
    sqlx::migrate::Migrator::with_migrations(earlier).run(&pool).await.unwrap();
    let [page, news, form] = [(); 3].map(|()| Uuid::now_v7());
    for (id, kind) in [(page, "page"), (news, "news"), (form, "form")] {
        sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(id).bind(kind).execute(&pool).await.unwrap();
    }
    let who = json!({ "kind": "staff", "name": "Ada" });
    for (item, number, title) in [(page, 1, "Visit"), (page, 2, "Come and visit"), (form, 1, "Health")] {
        let sql = "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by) VALUES ($1, $2, $3, $4, $5, '{}', '2030-01-01', 'harbor', $6, $7)";
        let id = Uuid::now_v7();
        sqlx::query(sql)
            .bind(id)
            .bind(item)
            .bind(number)
            .bind(title)
            .bind(json!({ "title": title }))
            .bind(json!([who]))
            .bind(&who)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO catalog.due (version_id, club_id, starts_on) VALUES ($1, $2, '2030-01-01')")
            .bind(id)
            .bind(Uuid::now_v7())
            .execute(&pool)
            .await
            .unwrap();
        if number == 2 {
            sqlx::query("INSERT INTO catalog.called_off (version_id, by) VALUES ($1, $2)").bind(id).bind(&who).execute(&pool).await.unwrap();
        }
    }
    sqlx::query("INSERT INTO catalog.draft (item_id, title, body, writers) VALUES ($1, 'Pool party', '{\"title\": \"Pool party\"}', $2)")
        .bind(news)
        .bind(json!([who]))
        .execute(&pool)
        .await
        .unwrap();

    let answer =
        "INSERT INTO catalog.approval (id, item_id, draft_version, approved, body, retires, note, by) VALUES ($1, $2, 1, false, '{}', false, 'Too long.', $3)";
    sqlx::query(answer).bind(Uuid::now_v7()).bind(news).bind(&who).execute(&pool).await.unwrap();
    let line = "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, after) VALUES ($1, $2, 'content.published', 'content', $3, '{\"kind\": \"page\"}')";
    sqlx::query(line).bind(Uuid::now_v7()).bind(&who).bind(page).execute(&pool).await.unwrap();
    let log = "SELECT string_agg(a::text, ' ' ORDER BY id) FROM platform.audit_log a";
    let logged: String = sqlx::query_scalar(log).fetch_one(&pool).await.unwrap();

    harbor::db::migrate(&pool).await.unwrap();
    let kept: Vec<(Uuid, String, String, Option<Value>, Value, Value)> =
        sqlx::query_as("SELECT id, kind, title, draft, versions, approvals FROM catalog.website_record ORDER BY kind").fetch_all(&pool).await.unwrap();
    assert_eq!(kept.len(), 2);
    let (first, second) = (&kept[0], &kept[1]);
    assert_eq!((first.0, first.2.as_str(), &first.3.as_ref().unwrap()["body"]["title"], &first.4), (news, "Pool party", &json!("Pool party"), &json!([])));
    assert_eq!((&first.5[0]["note"], &second.5), (&json!("Too long."), &json!([])));
    assert_eq!((second.0, second.2.as_str(), &second.3), (page, "Come and visit", &None));
    assert_eq!(
        (&second.4[0]["body"]["title"], &second.4[0]["called_off"], &second.4[1]["called_off"]["by"]["name"]),
        (&json!("Visit"), &Value::Null, &json!("Ada"))
    );
    // Nothing else went with them, and what is only added to is so again.
    // The rules Harbor begins with were not there before.
    let left: Vec<(Uuid,)> = sqlx::query_as("SELECT v.item_id FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id JOIN catalog.kind k ON k.code = i.kind WHERE k.definition ->> 'section' <> 'rules'")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(left, [(form,)]);
    let kinds: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog.kind WHERE code IN ('page', 'news')").fetch_one(&pool).await.unwrap();
    assert_eq!(kinds, 0);
    for table in ["version", "approval", "called_off", "website_record"] {
        for change in [
            format!("UPDATE catalog.{table} SET {} = {0}", if table == "called_off" { "version_id" } else { "id" }),
            format!("DELETE FROM catalog.{table}"),
            format!("TRUNCATE catalog.{table} CASCADE"),
        ] {
            let refused = sqlx::query(sqlx::AssertSqlSafe(change.clone())).execute(&pool).await.unwrap_err().to_string();
            assert!(refused.contains("is only added to"), "{change}: {refused}");
        }
    }
    assert_eq!(sqlx::query_scalar::<_, String>(log).fetch_one(&pool).await.unwrap(), logged, "the audit log is as it was");
    // An install with pages comes out as an empty one does.
    let updated = shape::shape(&pool).await;
    shape::empty(&pool).await;
    harbor::db::migrate(&pool).await.unwrap();
    let found = shape::differ(&shape::shape(&pool).await, &updated);
    assert!(found.is_empty(), "{found:#?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_says_how_often_it_is_paid_to_whoever_approves_it(pool: PgPool) {
    let c = Club::open(pool).await;
    let cap = c.write("retail", json!({ "name": "Swim cap" })).await;
    for role in ["Content editor", "Content approver"] {
        let who = Browser::staff(&c.app, &format!("{}@example.com", role.replace(' ', ".").to_lowercase()), &[(role, None)]).await;
        assert_eq!(who.get("/v1/plans").await.status, 403, "{role}");
        let all = ok(who.get("/v1/content").await);
        let row = |id: &str| all["items"].as_array().unwrap().iter().find(|i| i["id"] == id).unwrap().clone();
        let plan = row(&c.plan.to_string());
        assert_eq!((&plan["cadence"], &plan["prices"][0]["amount_minor"]), (&json!("monthly"), &json!(10_000)), "{role} {plan}");
        assert_eq!((&row(&c.price)["cadence"], &row(&cap)["cadence"]), (&json!("monthly"), &Value::Null), "{role}");
    }
    // Until a draft is published it is paid as before.
    c.change(&c.plan.to_string(), json!({ "billing_cadence": "yearly" })).await;
    let plans = ok(c.ada.get("/v1/content?kind=plan").await);
    assert_eq!(plans["items"][0]["cadence"], "monthly", "{plans}");
}
