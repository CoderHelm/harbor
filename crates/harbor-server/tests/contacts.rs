//! Phones, addresses, the way a member likes to be reached, whom to call in an emergency, and who may be here already.
#![allow(clippy::unwrap_used)]

mod common;

use common::club::*;
use common::members::World;
use common::{A_NEW_KEY, Browser, Reply, with_key};
use serde_json::{Value, json};
use sqlx::PgPool;

/// Somebody at the front desk of these clubs.
async fn desk(c: &Club, name: &str, clubs: &[&str]) -> Browser {
    harbor::auth::sign_in_link(&c.pool, "administrator@example.com", "Administrator").await.unwrap();
    let clubs = clubs.iter().map(|c| c.parse().unwrap()).collect();
    Browser::staff(&c.app, &format!("{name}@example.com"), &[("Front desk", Some(clubs))]).await
}

/// Makes a club know somebody.
async fn at_home(c: &Club, person: &str, club: &str) {
    sqlx::query("UPDATE people.person SET home_club_id = $2::uuid WHERE id = $1::uuid").bind(person).bind(club).execute(&c.pool).await.unwrap();
}

async fn seen(who: &Browser, person: &str) -> Value {
    who.get(&format!("/v1/people/{person}")).await.body
}

async fn put(who: &Browser, person: &str, what: &str, body: Value) -> Reply {
    let version = seen(who, person).await["version"].as_i64();
    who.send("PUT", &format!("/v1/people/{person}/{what}"), version.or(Some(1)), Some(body)).await
}

async fn kept(who: &Browser, person: &str) -> Vec<Value> {
    who.get(&format!("/v1/people/{person}/contacts")).await.body.as_array().cloned().unwrap_or_default()
}

fn field(r: &Reply) -> (u16, Option<&str>) {
    (r.status.as_u16(), r.body["field"].as_str())
}

#[sqlx::test]
async fn a_phone_is_changed_at_one_club_and_the_old_one_can_be_put_back(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, ADA, NORTH).await;
    let north = desk(&c, "ivy", &[NORTH]).await;
    assert_eq!(field(&put(&north, ADA, "phone", json!({ "phone": "abc" })).await), (422, Some("phone")));
    assert_eq!(field(&put(&north, ADA, "phone", json!({ "phone": null })).await), (422, Some("phone")), "there is none to take away");
    assert_eq!(field(&put(&north, ADA, "phone", json!({ "phone": "+1 212 555 0134", "club_id": SOUTH })).await), (422, Some("club_id")));
    let r = put(&north, ADA, "phone", json!({ "phone": "+1 (212) 555-0134", "label": "mobile" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let body = json!({ "phone": "+1 212 555 0135", "reason": "New number" });
    assert_eq!(north.send("PUT", &format!("/v1/people/{ADA}/phone"), Some(1), Some(body.clone())).await.status, 412);
    assert_eq!(put(&north, ADA, "phone", body.clone()).await.status, 200);
    let now = seen(&north, ADA).await;
    let contacts = now["contacts"].as_array().unwrap();
    assert_eq!((contacts.len(), &contacts[0]["value"], &contacts[0]["label"]), (1, &json!("+12125550135"), &json!("mobile")));
    assert_eq!((&contacts[0]["is_primary"], &contacts[0]["proven"], &contacts[0]["by_key"]), (&json!(true), &json!(false), &json!(false)));
    assert_eq!(put(&north, ADA, "phone", body).await.body["version"], now["version"], "the same again changes nothing");

    // Who, when, where and why, with the number that is over.
    let all = kept(&north, ADA).await;
    assert_eq!(all.len(), 2);
    let old = &all[1];
    assert_eq!((&old["value"], &old["ended_by"], &old["reason"]), (&json!("+12125550134"), &json!("ivy"), &json!("New number")));
    assert_eq!((&old["set_by"], &old["ended_at_club"], &old["ended_by_key"]), (&json!("ivy"), &json!("Tidewater North"), &json!(false)));
    assert!(old["ended_at"].is_string());

    let back = format!("/v1/people/{ADA}/contacts/{}/put-back", old["id"].as_str().unwrap());
    let r = north.send("POST", &back, now["version"].as_i64(), Some(json!({}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let contacts = seen(&north, ADA).await["contacts"].clone();
    assert_eq!((contacts.as_array().unwrap().len(), &contacts[0]["value"], &contacts[0]["is_primary"]), (1, &json!("+12125550134"), &json!(true)));
    assert_eq!(kept(&north, ADA).await.len(), 3, "nothing is written over");
    let current = format!("/v1/people/{ADA}/contacts/{}/put-back", contacts[0]["id"].as_str().unwrap());
    assert_eq!(north.send("POST", &current, r.body["version"].as_i64(), Some(json!({}))).await.status, 404, "it is not over");
}

#[sqlx::test]
async fn a_member_of_two_clubs_is_put_right_at_either_and_a_third_knows_nothing(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, EVE, SOUTH).await;
    let (north, south) = (desk(&c, "ivy", &[NORTH]).await, desk(&c, "max", &[SOUTH]).await);
    for (who, phone) in [(&north, "+12125550134"), (&south, "+12125550135")] {
        assert_eq!(put(who, EVE, "phone", json!({ "phone": phone })).await.status, 200, "one of the clubs that know her is enough");
    }
    let [a, b] = [kept(&north, EVE).await, kept(&south, EVE).await];
    assert_eq!((a.len(), &a), (2, &b), "both see the same");
    assert_eq!((&a[1]["ended_by"], &a[1]["ended_at_club"]), (&json!("max"), &json!("Tidewater South")));

    at_home(&c, ADA, NORTH).await;
    assert_eq!(put(&south, ADA, "phone", json!({ "phone": "+12125550136" })).await.status, 404);
    assert_eq!(put(&south, ADA, "address", json!({ "address": { "line1": "x", "city": "y" } })).await.status, 404);
    assert_eq!(put(&south, ADA, "contact-way", json!({ "contact_by": "text" })).await.status, 404);
    assert_eq!(put(&south, ADA, "emergency-contacts", json!({ "contacts": [] })).await.status, 404);
    assert_eq!(south.get(&format!("/v1/people/{ADA}/contacts")).await.status, 404);
}

#[sqlx::test]
async fn several_phones_and_which_one_comes_first(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, ADA, NORTH).await;
    let north = desk(&c, "ivy", &[NORTH]).await;
    put(&north, ADA, "phone", json!({ "phone": "+12125550134" })).await;
    put(&north, ADA, "phone", json!({ "phone": "+12125550135", "label": "work", "add": true })).await;
    let values = async || {
        let all = seen(&north, ADA).await["contacts"].clone();
        all.as_array().unwrap().iter().map(|c| (c["value"].as_str().unwrap().to_string(), c["is_primary"].as_bool().unwrap())).collect::<Vec<_>>()
    };
    let (one, two) = ("+12125550134".to_string(), "+12125550135".to_string());
    assert_eq!(values().await, vec![(one.clone(), true), (two.clone(), false)]);
    // Sending the second one makes it the main one, and the first stays beside it.
    assert_eq!(put(&north, ADA, "phone", json!({ "phone": two })).await.status, 200);
    assert_eq!(values().await, vec![(two.clone(), true), (one.clone(), false)]);
    // The one that is named goes, whichever it is.
    let second = seen(&north, ADA).await["contacts"][1]["id"].clone();
    assert_eq!(put(&north, ADA, "phone", json!({ "phone": null, "instead_of": second })).await.status, 200);
    assert_eq!(values().await, vec![(two, true)]);
    assert_eq!(field(&put(&north, ADA, "phone", json!({ "phone": one, "instead_of": second })).await), (422, Some("instead_of")));
}

#[sqlx::test]
async fn an_address_is_one_persons_and_stays_out_of_the_log(pool: PgPool) {
    let c = open(pool).await;
    for who in [ADA, BEN] {
        at_home(&c, who, NORTH).await;
    }
    let home = json!({ "name": "Moss family", "person_id": ADA });
    let home = c.post("/v1/households", None, home).await.body;
    c.post(&format!("/v1/households/{}/people", home["id"].as_str().unwrap()), home["version"].as_i64(), json!({ "person_id": BEN, "role": "partner" })).await;
    let north = desk(&c, "ivy", &[NORTH]).await;
    let to = json!({ "address": { "line1": "2 Quay Road", "city": "Tidewater", "postal_code": "02100", "country": "us" }, "reason": "They moved" });
    let r = put(&north, ADA, "address", to).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(seen(&north, ADA).await["contacts"][0]["country"], "US");
    assert_eq!(seen(&north, BEN).await["contacts"], json!([]), "the household keeps its own");
    let phone = put(&north, ADA, "phone", json!({ "phone": "+12125550134" })).await;
    assert_eq!(phone.status, 200);
    let people = json!({ "contacts": [{ "name": "Mira Moss", "relation": "Mother", "phone": "+12125550199" }] });
    assert_eq!(put(&north, ADA, "emergency-contacts", people).await.status, 200);

    let lines: Vec<String> =
        sqlx::query_scalar("SELECT concat(before, after) FROM platform.audit_log WHERE action = 'person.contact_changed'").fetch_all(&c.pool).await.unwrap();
    let events: Vec<String> =
        sqlx::query_scalar("SELECT data::text FROM platform.outbox_event WHERE type = 'person.updated'").fetch_all(&c.pool).await.unwrap();
    assert_eq!((lines.len(), lines.iter().filter(|l| l.contains("They moved")).count()), (3, 1), "{lines:?}");
    for l in lines.iter().chain(&events) {
        assert!(!["Quay", "0134", "Mira", "0199"].iter().any(|v| l.contains(v)), "{l}");
    }
}

#[sqlx::test]
async fn an_email_is_not_put_back_like_a_phone(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, ADA, NORTH).await;
    let id = "70000000-0000-7000-8000-000000000001";
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, created_at, ended_at) VALUES ($1::uuid, $2::uuid, 'email', 'ada@example.com', now() - interval '1 day', now())")
        .bind(id)
        .bind(ADA)
        .execute(&c.pool)
        .await
        .unwrap();
    let north = desk(&c, "ivy", &[NORTH]).await;
    let r = north.send("POST", &format!("/v1/people/{ADA}/contacts/{id}/put-back"), Some(1), Some(json!({}))).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(seen(&north, ADA).await["contacts"], json!([]));
}

#[sqlx::test]
async fn whom_to_call_is_for_people_only_and_leaves_nothing_behind(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, ADA, NORTH).await;
    let north = desk(&c, "ivy", &[NORTH]).await;
    let one = |name: &str| json!({ "name": name, "relation": "Mother", "phone": "+1 212 555 0199" });
    let r = put(&north, ADA, "emergency-contacts", json!({ "contacts": [one("A"), one("B"), one("C")] })).await;
    assert_eq!(field(&r), (422, Some("contacts")));
    assert_eq!(field(&put(&north, ADA, "emergency-contacts", json!({ "contacts": [one(" ")] })).await), (422, Some("name")));
    assert_eq!(put(&north, ADA, "emergency-contacts", json!({ "contacts": [one("Mira Moss"), one("Noa Moss")] })).await.status, 200);
    let names = seen(&north, ADA).await["emergency_contacts"].clone();
    assert_eq!((&names[0]["name"], &names[1]["name"], &names[0]["phone"]), (&json!("Mira Moss"), &json!("Noa Moss"), &json!("+12125550199")));

    let key = with_key(&c.app, &["people.read", "people.write"]).await.with("idempotency-key", A_NEW_KEY).with("if-match", "\"2\"");
    assert_eq!(key.get(&format!("/v1/people/{ADA}")).await.body["emergency_contacts"], Value::Null);
    let r = key.send("PUT", &format!("/v1/people/{ADA}/emergency-contacts"), Some(json!({ "contacts": [] }))).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("forbidden")));
    // Neither the search nor the look for somebody alike knows them.
    assert_eq!(north.get("/v1/people?search=2125550199").await.body["people"], json!([]));
    assert_eq!(north.post("/v1/people/alike", json!({ "phone": "+12125550199" })).await.body["people"], json!([]));

    assert_eq!(put(&north, ADA, "emergency-contacts", json!({ "contacts": [] })).await.status, 200);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM people.emergency_contact").fetch_one(&c.pool).await.unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test]
async fn how_they_like_to_be_reached(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, ADA, NORTH).await;
    let north = desk(&c, "ivy", &[NORTH]).await;
    assert_eq!(field(&put(&north, ADA, "contact-way", json!({ "contact_by": "pigeon" })).await), (422, Some("contact_by")));
    assert_eq!(put(&north, ADA, "contact-way", json!({ "contact_by": "text" })).await.body["contact_by"], "text");
    assert_eq!(put(&north, ADA, "contact-way", json!({ "contact_by": null })).await.body["contact_by"], Value::Null);
}

#[sqlx::test]
async fn what_a_key_wrote_says_so(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, ADA, NORTH).await;
    let key = with_key(&c.app, &["people.read", "people.write"]).await.with("idempotency-key", A_NEW_KEY).with("if-match", "\"1\"");
    let r = key.send("PUT", &format!("/v1/people/{ADA}/phone"), Some(json!({ "phone": "+12125550134" }))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let north = desk(&c, "ivy", &[NORTH]).await;
    assert_eq!(seen(&north, ADA).await["contacts"][0]["by_key"], true);
    let all = kept(&north, ADA).await;
    assert_eq!((&all[0]["set_by_key"], &all[0]["set_by"]), (&json!(true), &json!("test")));
}

#[sqlx::test]
async fn many_changes_by_one_caller_are_shown_once_and_stop_nobody(pool: PgPool) {
    let c = open(pool).await;
    at_home(&c, ADA, NORTH).await;
    let north = desk(&c, "ivy", &[NORTH]).await;
    let mut version = 1;
    for n in 0..33 {
        let way = if n % 2 == 0 { "phone" } else { "text" };
        let r = north.send("PUT", &format!("/v1/people/{ADA}/contact-way"), Some(version), Some(json!({ "contact_by": way }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
        version = r.body["version"].as_i64().unwrap();
    }
    let lines: Vec<(Option<uuid::Uuid>, String)> =
        sqlx::query_as("SELECT person_id, actor ->> 'name' FROM platform.audit_log WHERE action = 'contacts.many_changed'").fetch_all(&c.pool).await.unwrap();
    // The count begins again on the hour, so a test that runs across it may not reach the number.
    assert!(lines.len() <= 1 && lines.iter().all(|l| l == &(None, "ivy".to_string())), "{lines:?}");
    let most: i32 = sqlx::query_scalar("SELECT max(n) FROM members.rate WHERE bucket LIKE 'contacts:%'").fetch_one(&c.pool).await.unwrap();
    assert_eq!(lines.len(), usize::from(most > 30));
}

#[sqlx::test]
async fn who_may_be_here_already(pool: PgPool) {
    let c = open(pool).await;
    for (who, club) in [(ADA, NORTH), (BEN, NORTH), (CAM, SOUTH)] {
        at_home(&c, who, club).await;
    }
    let sql = format!(
        "INSERT INTO people.person_contact (id, person_id, kind, value, label, is_primary) VALUES (gen_random_uuid(), '{ADA}', 'email', 'Ada@example.com', NULL, true),
           (gen_random_uuid(), '{ADA}', 'phone', '+12125550134', NULL, true), (gen_random_uuid(), '{BEN}', 'phone', '+12125550134', 'Emergency', false),
           (gen_random_uuid(), '{CAM}', 'email', 'cam@example.com', NULL, true)"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
    let north = desk(&c, "ivy", &[NORTH]).await;
    let ask = async |body: Value| {
        let r = north.post("/v1/people/alike", body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body["people"].as_array().unwrap().clone()
    };
    let found =
        ask(json!({ "email": " ADA@example.com ", "phone": "(212) 555-0134", "first_name": "Adah", "last_name": "moss", "birth_date": "1980-02-03" })).await;
    assert_eq!(found.len(), 1, "a phone for emergencies is somebody else's");
    assert_eq!((&found[0]["name"], &found[0]["matched_by"]), (&json!("Ada Moss"), &json!(["email", "name", "phone"])));
    assert_eq!((&found[0]["birth_year"], &found[0]["home_club"]), (&json!(1980), &json!("Tidewater North")));
    let keys: Vec<_> = found[0].as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys.len(), 6, "and nothing else of hers: {keys:?}");
    // A name alone, half an email and nothing at all find nobody.
    for body in
        [json!({ "first_name": "Ada", "last_name": "Moss" }), json!({ "email": "ada@" }), json!({}), json!({ "last_name": "Moss", "birth_date": "1980-02-03" })]
    {
        assert_eq!(ask(body).await, Vec::<Value>::new());
    }
    // Somebody at another club looks the same as nobody.
    let (there, nobody) = (
        north.post("/v1/people/alike", json!({ "email": "cam@example.com" })).await,
        north.post("/v1/people/alike", json!({ "email": "nobody@example.com" })).await,
    );
    assert_eq!((there.status, &there.bytes), (nobody.status, &nobody.bytes));

    // Whoever only reads may not ask, and nobody goes through a list with it.
    let reads = with_key(&c.app, &["people.read"]).await;
    assert_eq!(reads.send("POST", "/v1/people/alike", Some(json!({ "email": "ada@example.com" }))).await.status, 403);
    sqlx::query("UPDATE members.rate SET n = 5000 WHERE bucket LIKE 'alike:%'").execute(&c.pool).await.unwrap();
    let full: i64 = sqlx::query_scalar("SELECT count(*) FROM members.rate WHERE bucket LIKE 'alike:%' AND starts_at + interval '1 hour' > now()")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let r = north.post("/v1/people/alike", json!({ "email": "ada@example.com" })).await;
    assert_eq!(r.status.as_u16(), if full == 1 { 429 } else { 200 }, "{}", r.body);
}

#[sqlx::test]
async fn an_address_comes_along_when_somebody_is_added(pool: PgPool) {
    let c = open(pool).await;
    let body = json!({ "first_name": "Orla", "last_name": "Finch", "home_club_id": NORTH, "address": { "line1": "2 Quay Road", "city": "Tidewater" } });
    let r = c.post("/v1/people", None, body).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let orla = c.desk.get(&format!("/v1/people/{}", r.body["id"].as_str().unwrap())).await.body;
    assert_eq!((&orla["contacts"][0]["kind"], &orla["contacts"][0]["line1"]), (&json!("address"), &json!("2 Quay Road")));
}

#[sqlx::test]
async fn two_records_made_one_keep_whom_to_call_once(pool: PgPool) {
    let c = open(pool).await;
    for who in [ADA, CAM] {
        at_home(&c, who, NORTH).await;
    }
    let all = Browser::staff(&c.app, "administrator@example.com", &[]).await;
    let one = |name: &str| json!({ "name": name, "phone": "+12125550199" });
    put(&all, ADA, "emergency-contacts", json!({ "contacts": [one("Mira Moss")] })).await;
    put(&all, CAM, "emergency-contacts", json!({ "contacts": [one("mira moss"), one("Noa Moss")] })).await;
    put(&all, CAM, "contact-way", json!({ "contact_by": "text" })).await;
    let (keep, gone) = (seen(&all, ADA).await["version"].as_i64(), seen(&all, CAM).await["version"].clone());
    let r = all.send("POST", &format!("/v1/people/{ADA}/merge"), keep, Some(json!({ "other_id": CAM, "other_version": gone, "reason": "Same card" }))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let ada = seen(&all, ADA).await;
    assert_eq!((ada["emergency_contacts"].as_array().unwrap().len(), &ada["contact_by"]), (2, &json!("text")));
}

/// The way they like to be reached and whom to call are in the files that Harbor reads and writes.
#[sqlx::test]
async fn whom_to_call_comes_with_the_files_and_whoever_was_taken_out_stays_out(pool: PgPool) {
    let app = common::app(pool.clone());
    let people = "id,first_name,last_name,birth_date,contact_by\nP1,Ada,Moss,1980-02-03,text\nP2,Ben,Moss,2016-05-06,\n";
    let load = async |rows: &str| {
        let calls = format!("id,person_id,name,relation,phone\n{rows}");
        let files = common::folder(&[("people", people), ("emergency_contacts", &calls)]);
        let done = harbor::imports::run_folder(&app, &files, "x", false, &common::actor()).await.unwrap();
        assert_eq!(done.state, "done", "{:?}", done.failure);
    };
    let names = async || {
        let sql = "SELECT concat_ws(' ', name, phone) FROM people.emergency_contact ORDER BY id";
        sqlx::query_scalar::<_, String>(sql).fetch_all(&pool).await.unwrap()
    };
    let one = "E1,P1,Mira Moss,mother,+1 212 555 0199\n";
    load(&format!("{one}E2,P1,Noa Moss,,+12125550198\nE3,P1,Third One,,+12125550197\nE4,P2,Ada Moss,,nonsense\n")).await;
    assert_eq!(names().await, ["Mira Moss +12125550199", "Noa Moss +12125550198"], "two each, with a phone that is one");
    let way: Option<String> = sqlx::query_scalar("SELECT contact_by FROM people.person WHERE first_name = 'Ada'").fetch_one(&pool).await.unwrap();
    assert_eq!(way.as_deref(), Some("text"));
    sqlx::query("DELETE FROM people.emergency_contact").execute(&pool).await.unwrap();
    load(one).await;
    load("E1,P1,Mira Moss,mother,+1 212 555 0196\n").await;
    assert_eq!(names().await, Vec::<String>::new());
}

/// Nobody has shown that a phone is theirs. Whoever teaches Harbor to send texts proves a phone first, and only then
/// changes this.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_phone_that_nobody_has_proven_opens_nothing(pool: PgPool) {
    let w = World::new(pool).await;
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) SELECT gen_random_uuid(), id, 'phone', '+12125550134', true FROM people.person WHERE first_name = 'Ada'
        ON CONFLICT (person_id, kind) WHERE is_primary AND ended_at IS NULL DO UPDATE SET value = excluded.value")
        .await;
    let page = w.open(&[]).await;
    let mails = async || w.count("SELECT count(*) FROM platform.outbox_event").await;
    let before = mails().await;
    page.post("/v1/oauth/email", &[("email", "+12125550134")]).await;
    assert_eq!((page.mailed().await, mails().await), (None, before), "a phone gets no code");
    assert_eq!(w.count("SELECT count(*) FROM members.live_sign_in").await, 0);
}

/// Every place that reads a phone, and why it may. A new one is looked at by somebody before it stands here: it must not
/// sign anybody in, give an account back, or send a link that opens or pays something.
#[test]
fn every_place_that_reads_a_phone_is_known() {
    const KNOWN: [(&str, &str); 7] = [
        ("contacts.rs", "staff write it down, and it helps to find somebody who is here already"),
        ("content/demo.rs", "the phone of a club on its page"),
        ("demo.rs", "invented people"),
        ("demo_memberships.rs", "invented people"),
        ("developer/me.rs", "the member reads and changes their own, signed in with something else"),
        ("merge.rs", "shown beside the other record"),
        ("people.rs", "shown to staff and searched by them"),
    ];
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut folders, mut found) = (vec![src.clone()], Vec::new());
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                if text.contains("'phone'") || text.contains("\"phone\"") {
                    found.push(path.strip_prefix(&src).unwrap().to_string_lossy().into_owned());
                }
            }
        }
    }
    found.sort();
    assert_eq!(found, KNOWN.map(|k| k.0), "say here why a new place may read a phone");
}
