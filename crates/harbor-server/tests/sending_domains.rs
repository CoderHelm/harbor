#![allow(dead_code, clippy::unwrap_used)]

//! The domain a club sends email from: what AWS is asked, what its answers say, and the invitations that go out from it.

mod common;

use common::provider::{Provider, trip, with_passwords};
use common::{Browser, Reply, app, with_key};
use harbor::app::{App, Job, Work};
use harbor::messages::domains;
use serde_json::{Value, json};
use sqlx::PgPool;

struct Club {
    app: App,
    grace: Browser,
    _passwords: Provider,
}

impl Club {
    /// Somebody who has just signed in, and then a Harbor as it runs on AWS, where every question to it is a file.
    async fn open(pool: PgPool) -> Self {
        let passwords = Provider::start().await;
        let here = with_passwords(app(pool), &passwords);
        let mut grace = Browser::new(&here);
        assert_eq!(trip(&grace, &passwords, "sign_in", Some("password")).await.status, 200);
        let app = App { work: Work::Queue, directory: None, address: Some("https://harbor.tidewater.example.com".into()), ..here };
        grace.client.app = app.clone();
        Self { app, grace, _passwords: passwords }
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&self.app.pool).await.unwrap();
    }

    /// The questions to AWS that nobody has answered yet, each once.
    async fn asked(&self) -> Vec<Value> {
        let mut all = vec![];
        for key in self.app.files.list("updates/requests/").await.unwrap() {
            let ask: Value = serde_json::from_slice(&self.app.files.get(&key).await.unwrap().unwrap()).unwrap();
            self.app.files.remove(&key).await.unwrap();
            all.extend(ask.get("email").cloned());
        }
        all
    }

    /// The function answers the newest question.
    async fn answers(&self, verified: bool, more: Value) -> Value {
        let ask = self.asked().await.pop().unwrap();
        let domain = ask["domain"].as_str().unwrap();
        let mut answer = json!({
            "asked": ask["id"], "checked_at": chrono::Utc::now(), "problem": null, "zone": null,
            "identity": { "verified": verified, "status": if verified { "SUCCESS" } else { "PENDING" }, "records": [
                { "name": format!("a1._domainkey.{domain}"), "value": "a1.dkim.amazonses.com" }, { "name": format!("b2._domainkey.{domain}"), "value": "b2.dkim.amazonses.com" }] },
            "account": { "everyone": false, "sending": true, "a_day": 200, "review": null, "region": "us-east-1" },
        });
        for (part, value) in more.as_object().unwrap() {
            answer[part] = value.clone();
        }
        self.app.files.put(&format!("updates/email/{domain}.json"), serde_json::to_vec(&answer).unwrap()).await.unwrap();
        ask
    }

    async fn add(&self, domain: &str) -> Reply {
        self.grace.post("/v1/sending-domains", json!({ "domain": domain })).await
    }

    async fn now(&self) -> Value {
        let r = self.grace.get("/v1/sending-domains").await;
        assert_eq!((r.status.as_u16(), &r.body["can"]), (200, &json!(true)), "{}", r.body);
        r.body["domains"][0].clone()
    }

    async fn step(&self) -> Value {
        let all = self.grace.get("/v1/setup").await.body;
        all["steps"].as_array().unwrap().iter().find(|s| s["code"] == "messages").unwrap().clone()
    }
}

fn refused(r: &Reply, status: u16, part: &str) {
    assert!(r.status == status && r.body["detail"].as_str().unwrap_or_default().contains(part), "{} {}", r.status, r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_domain_is_set_up_from_its_name_to_the_day_it_sends(pool: PgPool) {
    let c = Club::open(pool).await;
    assert_eq!(c.grace.get("/v1/sending-domains").await.body, json!({ "can": true, "domains": [] }));
    let r = c.add(" https://Tidewater.example.com/ ").await;
    assert_eq!(
        (r.status.as_u16(), &r.body["domain"], &r.body["state"], &r.body["busy"]),
        (202, &json!("tidewater.example.com"), &json!("asking"), &json!(true)),
        "{}",
        r.body
    );
    let ask = c.answers(false, json!({})).await;
    assert_eq!((&ask["domain"], &ask["act"]), (&json!("tidewater.example.com"), &json!("make")));

    let now = c.now().await;
    assert_eq!((&now["state"], &now["busy"], &now["problem"]), (&json!("waiting"), &json!(false), &Value::Null), "{now}");
    assert_eq!(now["records"][0], json!({ "name": "a1._domainkey.tidewater.example.com", "value": "a1.dkim.amazonses.com", "seen": null }));
    assert_eq!(now["account"]["everyone"], false);

    // A function that can call out looks for the records, and says which are there.
    let id = now["id"].as_str().unwrap().parse().unwrap();
    c.app.run(Job::Domain(id), None).await.unwrap();
    let look: Value = serde_json::from_slice(&c.app.files.get(&format!("outgoing/look-{id}.json")).await.unwrap().unwrap()).unwrap();
    assert_eq!(look["names"], json!(["a1._domainkey.tidewater.example.com", "b2._domainkey.tidewater.example.com"]));
    let seen = [("a1._domainkey.tidewater.example.com", "there"), ("b2._domainkey.tidewater.example.com", "twice")];
    domains::save_seen(&c.app, id, &seen.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect()).await.unwrap();
    let now = c.now().await;
    assert_eq!((&now["records"][0]["seen"], &now["records"][1]["seen"]), (&json!("there"), &json!("twice")));

    // It was asked a moment ago, so looking at the page asks nothing. A minute later it does.
    assert!(c.asked().await.is_empty());
    c.sql("UPDATE messages.sending_domain SET asked_at = now() - interval '1 minute'").await;
    c.now().await;
    assert_eq!(
        c.answers(true, json!({ "account": { "everyone": true, "sending": true, "a_day": 50000, "review": "GRANTED", "region": "us-east-1" } })).await["act"],
        "look"
    );
    let now = c.now().await;
    assert_eq!((&now["state"], &now["account"]["everyone"]), (&json!("verified"), &json!(true)));
    // Once it is verified only the hourly work looks.
    c.sql("UPDATE messages.sending_domain SET asked_at = now() - interval '2 hours'").await;
    c.now().await;
    assert!(c.asked().await.is_empty());
    domains::keep(&c.app).await.unwrap();
    assert_eq!(c.asked().await.len(), 1);

    // The check of a sender there knows the key and asks nobody for its name.
    let r = c.grace.post("/v1/message-adapters", json!({ "name": "Email", "kind": "ses", "from": "Tidewater <hello@news.tidewater.example.com>" })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let adapter = r.body["adapter"]["id"].as_str().unwrap().parse().unwrap();
    c.app.run(Job::Sender(adapter), None).await.unwrap();
    let look: Value = serde_json::from_slice(&c.app.files.get(&format!("outgoing/look-{adapter}.json")).await.unwrap().unwrap()).unwrap();
    assert_eq!((&look["signs"], &look["dkim"], &look["names"]), (&json!(true), &Value::Null, &Value::Null));

    let log = c.grace.get("/v1/audit-log").await.body.to_string();
    assert_eq!(log.matches("sending_domain.added").count(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_to_an_older_question_changes_nothing_and_trouble_hides_nothing(pool: PgPool) {
    let c = Club::open(pool).await;
    c.add("tidewater.example.com").await;
    c.answers(false, json!({})).await;
    assert_eq!(c.now().await["state"], "waiting");
    let check = format!("/v1/sending-domains/{}/check", c.now().await["id"].as_str().unwrap());
    // Pressed twice, it asks once.
    for _ in 0..2 {
        assert_eq!(c.grace.post(&check, json!({})).await.status, 202);
    }
    c.app
        .files
        .put(
            "updates/email/tidewater.example.com.json",
            serde_json::to_vec(&json!({ "asked": uuid::Uuid::now_v7(), "checked_at": chrono::Utc::now() })).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!((&c.now().await["busy"], &c.now().await["state"]), (&json!(true), &json!("waiting")));
    // AWS could not be asked this time. The records stay on the page.
    c.answers(false, json!({ "problem": "Rate exceeded", "identity": null, "account": null })).await;
    let now = c.now().await;
    assert_eq!((&now["problem"], &now["state"], now["records"].as_array().unwrap().len()), (&json!("Rate exceeded"), &json!("waiting"), 2), "{now}");
    assert_eq!(c.grace.post(&check, json!({})).await.status, 202);
    assert!(c.asked().await.len() == 1);
    c.sql("UPDATE messages.sending_domain SET asked_at = now() - interval '4 minutes'").await;
    let shown = domains::all(&c.app).await.unwrap().remove(0);
    assert!(!shown.busy && shown.problem.unwrap().contains("no answer came"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn records_are_added_only_to_the_zone_of_this_harbor(pool: PgPool) {
    let c = Club::open(pool).await;
    c.add("tidewater.example.com").await;
    c.answers(false, json!({})).await;
    let path = format!("/v1/sending-domains/{}/records", c.now().await["id"].as_str().unwrap());
    refused(&c.grace.post(&path, json!({})).await, 409, "Add them where the domain is managed");
    c.sql("UPDATE messages.sending_domain SET found = found || '{\"zone\": \"example.com\"}'").await;
    assert_eq!(c.now().await["zone"], "example.com");
    // Everything is there for it, and a key with the right still does not.
    for what in [path.clone(), path.replace("/records", "/check")] {
        let key = with_key(&c.app, &["settings.manage"]).await;
        refused(&key.with("idempotency-key", "one").send("POST", &what, Some(json!({}))).await, 403, "A key cannot");
    }
    assert!(c.asked().await.is_empty());
    c.sql("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(c.grace.post(&path, json!({})).await.body["type"], "prove_again");
    c.sql("UPDATE platform.staff_session SET proved_at = now()").await;
    assert_eq!(c.grace.post(&path, json!({})).await.status, 202);
    let asked = c.asked().await;
    assert_eq!((asked.len(), &asked[0]["act"]), (1, &json!("records")));
    refused(&c.grace.post(&path, json!({})).await, 409, "being asked");
    let log = c.grace.get("/v1/audit-log").await.body.to_string();
    assert!(log.contains("sending_domain.records_added"), "Activity names it");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_may_set_up_a_domain_and_where(pool: PgPool) {
    let c = Club::open(pool).await;
    for bad in ["", "tidewater", "../updates/status"] {
        assert_eq!(c.add(bad).await.status, 422, "{bad}");
    }
    let key = with_key(&c.app, &["settings.manage"]).await;
    let by_key = key.with("idempotency-key", "one").send("POST", "/v1/sending-domains", Some(json!({ "domain": "tidewater.example.com" }))).await;
    refused(&by_key, 403, "A key cannot");
    c.sql("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(c.add("tidewater.example.com").await.body["type"], "prove_again");
    assert!(c.asked().await.is_empty());
    c.sql("UPDATE platform.staff_session SET proved_at = now()").await;
    // On a machine of its own there is no Amazon SES to set up.
    let mut here = c.grace;
    here.client.app = App { work: Work::Here, ..c.app.clone() };
    assert_eq!(here.get("/v1/sending-domains").await.body["can"], false);
    refused(&here.post("/v1/sending-domains", json!({ "domain": "tidewater.example.com" })).await, 409, "no Amazon SES of its own");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn invitations_come_from_the_club_only_when_everybody_can_be_written_to(pool: PgPool) {
    let c = Club::open(pool).await;
    let role: uuid::Uuid = sqlx::query_scalar("SELECT id FROM platform.role WHERE name = 'Front desk'").fetch_one(&c.app.pool).await.unwrap();
    let letter = async |name: &str| {
        let body = json!({ "name": name, "email": format!("{name}@tidewater.example.com"), "way": "password", "roles": [{ "role_id": role, "clubs": null }] });
        let r = c.grace.post("/v1/staff", body).await;
        assert_eq!(r.status, 201, "{}", r.body);
        let key = c.app.files.list("directory/requests/").await.unwrap().pop().unwrap();
        let ask: Value = serde_json::from_slice(&c.app.files.get(&key).await.unwrap().unwrap()).unwrap();
        c.app.files.remove(&key).await.unwrap();
        ask.to_string()
    };
    assert!(!letter("ada").await.contains("hello@"));
    let r = c.grace.post("/v1/message-adapters", json!({ "name": "Email", "kind": "ses", "from": "Tidewater <hello@tidewater.example.com>" })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    c.add("tidewater.example.com").await;
    c.answers(true, json!({})).await;
    c.now().await;
    assert!(!letter("ben").await.contains("hello@"), "AWS lets it write only to verified addresses");
    c.sql("UPDATE messages.sending_domain SET found = jsonb_set(found, '{account,everyone}', 'true')").await;
    let ask = letter("cleo").await;
    assert!(
        ask.contains("hello@tidewater.example.com") && ask.contains("https://harbor.tidewater.example.com"),
        "it names the sender and the address of Harbor"
    );
    c.sql("UPDATE messages.adapter SET switched_on = false").await;
    assert!(!letter("dina").await.contains("hello@"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_step_says_how_far_the_domain_is(pool: PgPool) {
    let c = Club::open(pool).await;
    let says = async |state: &str, part: &str| {
        let s = c.step().await;
        assert!(s["state"] == state && s["found"].as_str().unwrap().contains(part), "{s}");
    };
    says("todo", "Add a club first").await;
    let r = c.grace.post("/v1/clubs", json!({ "name": "Tidewater North", "time_zone": "America/New_York", "currency": "USD", "country": "US" })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    says("todo", "no way to send email").await;
    c.add("tidewater.example.com").await;
    c.answers(false, json!({})).await;
    says("waiting", "has not found the records of tidewater.example.com").await;
    c.sql("UPDATE messages.sending_domain SET found = jsonb_set(found, '{identity,verified}', 'true')").await;
    says("todo", "tidewater.example.com can send email").await;
    c.grace.post("/v1/message-adapters", json!({ "name": "Email", "kind": "ses", "from": "hello@tidewater.example.com" })).await;
    says("wrong", "only addresses that are verified").await;
    c.sql("UPDATE messages.sending_domain SET found = jsonb_set(found, '{account,review}', '\"PENDING\"')").await;
    says("waiting", "looking at the request").await;
    c.sql("UPDATE messages.sending_domain SET found = jsonb_set(found, '{account,everyone}', 'true')").await;
    says("todo", "No messages to members yet").await;
}
