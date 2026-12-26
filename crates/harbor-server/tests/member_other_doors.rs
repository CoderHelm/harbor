//! A second way to the same change asks for what the first one asks for: emails that arrive with a merge or an
//! import, rights over a child, a sign-in through a club's own, and what is left when something ends.
#![allow(clippy::unwrap_used)]

mod common;

use common::members::{BACK, Device, World, text};
use common::{Browser, Client, actor, folder, with_key};
use harbor::imports;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ADA: &str = "ada@example.com";
const OTHER: &str = "stranger@example.com";
const LIVE: &str = "SELECT count(*) FROM members.live_sign_in";
const HELD: &str = "SELECT count(*) FROM members.email_change WHERE proved_at IS NULL AND settled_at IS NULL";

async fn person(w: &World, first: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = $1").bind(first).fetch_one(&w.app.pool).await.unwrap()
}

/// A second record that looks like Ada, with an email of its own.
async fn second(w: &World, email: &str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ($1, 'Adah', 'Moss', '1980-02-03')")
        .bind(id)
        .execute(&w.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES (gen_random_uuid(), $1, 'email', $2, true)")
        .bind(id)
        .bind(email)
        .execute(&w.app.pool)
        .await
        .unwrap();
    id
}

async fn merge(staff: &Browser, keep: Uuid, gone: Uuid) -> common::Reply {
    let both = staff.get(&format!("/v1/people/{keep}/merge/{gone}")).await.body;
    let body = json!({ "other_id": gone, "other_version": both["other"]["version"], "reason": "Same card" });
    staff.send("POST", &format!("/v1/people/{keep}/merge"), both["keep"]["version"].as_i64(), Some(body)).await
}

/// Which emails were told about each new one.
async fn told(w: &World) -> Vec<(String, Vec<String>)> {
    w.app.publish().await;
    let all: Vec<(Uuid, String, Vec<String>)> =
        sqlx::query_as("SELECT id, email, before FROM members.email_change ORDER BY made_at, email").fetch_all(&w.app.pool).await.unwrap();
    for (id, _, before) in &all {
        for (n, to) in before.iter().enumerate() {
            let mail = w.app.files.get(&format!("mail/{id}-{n}.txt")).await.unwrap().unwrap();
            let mail = String::from_utf8(mail).unwrap();
            assert!(mail.starts_with(&format!("To: {to}\n")) && mail.contains("not-me?token="), "{mail}");
        }
    }
    all.into_iter().map(|(_, email, before)| (email, before)).collect()
}

/// What stands in the way of money, if anything.
async fn money(w: &World, tokens: &Value) -> String {
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club LIMIT 1").fetch_one(&w.app.pool).await.unwrap();
    let client = Client::new(&w.app).with("authorization", &format!("Bearer {}", text(tokens, "access_token"))).with("idempotency-key", common::A_NEW_KEY);
    let body = json!({ "club_id": club, "purpose": "store_method", "return_url": BACK });
    client.send("POST", "/v1/me/payment-pages", Some(body)).await.body["type"].as_str().unwrap_or_default().into()
}

fn stopped(kind: &str) -> bool {
    ["prove_again", "prove_better", "email_unproven"].contains(&kind)
}

fn email(of: &str) -> (String, Vec<String>) {
    let before = if of == ADA { OTHER } else { ADA };
    (of.into(), vec![before.into()])
}

// ---------------------------------------------------------------- another email

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_comes_with_a_merge_is_a_new_email(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    let gone = second(&w, OTHER).await;
    let both = staff.get(&format!("/v1/people/{ada}/merge/{gone}")).await.body;
    let r = merge(&staff, ada, gone).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // Either record may be the one somebody made up, so each email hears of the other.
    let all = told(&w).await;
    assert!(all.contains(&email(OTHER)) && all.contains(&email(ADA)), "{all:?}");
    assert!(both["doubts"].to_string().contains(&format!("Their emails differ: {ADA} and {OTHER}.")), "{both}");
    // Money waits for the one that is new, and the old one can stop it.
    let old = w.sign_in(ADA, None).await;
    assert_eq!(money(&w, &old).await, "email_unproven");
    let id: Uuid = sqlx::query_scalar("SELECT id FROM members.email_change WHERE email = $1").bind(OTHER).fetch_one(&w.app.pool).await.unwrap();
    let mail = String::from_utf8(w.app.files.get(&format!("mail/{id}-0.txt")).await.unwrap().unwrap()).unwrap();
    let token = mail.split("token=").nth(1).unwrap().trim().to_string();
    assert_eq!(w.call("POST", "/v1/oauth/not-me", &[], Some(&[("token", &token)])).await.status, 200);
    let page = w.open(&[]).await;
    page.post("/v1/oauth/email", &[("email", OTHER)]).await;
    assert_eq!(page.mailed().await, None, "nobody comes in with it now");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whichever_record_is_kept_its_member_hears_of_the_other_email(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    let kept = second(&w, OTHER).await;
    assert_eq!(merge(&staff, kept, ada).await.status, 200);
    assert!(told(&w).await.contains(&email(OTHER)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_records_are_made_one_by_somebody_who_just_signed_in(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    let gone = second(&w, OTHER).await;
    let key = with_key(&w.app, &["people.read", "people.write"]).await.with("idempotency-key", common::A_NEW_KEY).with("if-match", "\"1\"");
    let r = key.send("POST", &format!("/v1/people/{ada}/merge"), Some(json!({ "other_id": gone, "other_version": 1, "reason": "x" }))).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("forbidden")), "{}", r.body);
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    let r = merge(&staff, ada, gone).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("prove_again")), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_comes_with_an_import_is_a_new_email(pool: PgPool) {
    let w = World::new(pool).await;
    let people = "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,2016-05-06\nP3,Cal,Moss,1981-02-03\n";
    let load = async |contacts: &str| {
        let contacts = format!("id,person_id,kind,value,is_primary\nE1,P1,email,{ADA},true\nE2,P2,email,{ADA},true\n{contacts}");
        let done = imports::run_folder(&w.app, &folder(&[("people", people), ("contacts", &contacts)]), "x", true, &actor()).await.unwrap();
        assert_eq!(serde_json::to_value(&done).unwrap()["state"], "done", "{}", serde_json::to_value(&done).unwrap());
    };
    load("E3,P3,email,cal@example.com,true\nE4,P1,phone,+1 212 555 0142,true\n").await;
    assert_eq!(told(&w).await, vec![]);
    // The same line of the file, now with another person and another value.
    load("E3,P1,email,stranger@example.com,false\nE4,P1,phone,+1 212 555 0142,true\n").await;
    assert_eq!(told(&w).await, vec![email(OTHER)]);
    // A phone number that becomes an email.
    w.run("DELETE FROM members.email_change").await;
    load("E3,P3,email,cal@example.com,true\nE4,P1,email,second@example.com,false\n").await;
    let all = told(&w).await;
    assert!(all.iter().any(|(email, before)| email == "second@example.com" && before.contains(&ADA.to_string())), "{all:?}");
    // One that was over and is brought back.
    w.run("UPDATE people.person_contact SET ended_at = now() WHERE value = 'second@example.com'").await;
    w.run("DELETE FROM members.email_change").await;
    w.run("UPDATE people.person_contact SET ended_at = NULL WHERE value = 'second@example.com'").await;
    assert_eq!(told(&w).await, vec![("second@example.com".into(), vec![ADA.into()])]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_put_an_email_right_by_hand(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    let old = w.sign_in(ADA, None).await;
    let path = format!("/v1/people/{ada}/email");
    let version = async || staff.get(&format!("/v1/people/{ada}")).await.body["version"].as_i64();
    let put = async |body: Value| staff.send("PUT", &path, version().await, Some(body)).await;
    for (body, field) in [
        (json!({ "email": "nonsense", "how": "x" }), "email"),
        (json!({ "email": "new@example.com", "how": " " }), "how"),
        (json!({ "email": "new@example.com", "how": "x", "instead_of": Uuid::now_v7() }), "instead_of"),
    ] {
        let r = put(body).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some(field)), "{}", r.body);
    }
    let good = json!({ "email": "new@example.com", "how": "Came with a passport" });
    let key = with_key(&w.app, &["people.read", "people.write"]).await.with("idempotency-key", common::A_NEW_KEY).with("if-match", "\"1\"");
    assert_eq!(key.send("PUT", &path, Some(good.clone())).await.body["type"], "forbidden");
    assert_eq!(staff.send("PUT", &path, Some(99), Some(good.clone())).await.status, 412);
    let r = put(good.clone()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // The old one is told, what stood on it ends, and it is in the log with how they know.
    assert_eq!(told(&w).await, vec![("new@example.com".into(), vec![ADA.into()])]);
    assert_eq!((w.me("Bearer", &old, None).await.status, w.count(LIVE).await), (401, 0));
    let line: Value = sqlx::query_scalar("SELECT jsonb_build_array(actor ->> 'kind', before ->> 'email', after ->> 'email', after ->> 'reason') FROM platform.audit_log WHERE action = 'person.email_changed'").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(line, json!(["staff", ADA, "new@example.com", "Came with a passport"]));
    let contacts = staff.get(&format!("/v1/people/{ada}")).await.body["contacts"].clone();
    let emails: Vec<_> = contacts.as_array().unwrap().iter().filter(|c| c["kind"] == "email").collect();
    assert_eq!((emails.len(), &emails[0]["value"], &emails[0]["is_primary"]), (1, &json!("new@example.com"), &json!(true)));
    // Saying the same again changes nothing, and a second one can be taken away.
    let was = version().await;
    assert_eq!((put(good).await.status.as_u16(), version().await), (200, was));
    let extra = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value) VALUES ($1, $2, 'email', $3)")
        .bind(extra)
        .bind(ada)
        .bind(OTHER)
        .execute(&w.app.pool)
        .await
        .unwrap();
    assert_eq!(w.count(HELD).await, 2);
    assert_eq!(put(json!({ "email": null, "instead_of": extra, "how": "It is not hers" })).await.status, 200);
    let new = w.sign_in("new@example.com", None).await;
    assert!(!stopped(&money(&w, &new).await), "an email that is gone holds nothing up");
    // Not at a club they do not know her at, and not from a screen that was left open.
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('0190a000-0000-7000-8000-00000000000b', 'Tidewater South', 'America/New_York', 'USD', 'US')").await;
    let south = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec!["0190a000-0000-7000-8000-00000000000b".parse().unwrap()]))]).await;
    let body = json!({ "email": OTHER, "how": "x" });
    assert_eq!(south.send("PUT", &path, Some(1), Some(body.clone())).await.status, 404);
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(put(body).await.body["type"], "prove_again");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_was_put_back_holds_nothing_up(pool: PgPool) {
    let w = World::new(pool).await;
    w.run("UPDATE people.person_contact SET value = 'wrong@example.com' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Ada')").await;
    w.run("UPDATE people.person_contact SET value = 'ada@example.com' WHERE value = 'wrong@example.com'").await;
    let ada = w.sign_in(ADA, None).await;
    let kind = money(&w, &ada).await;
    assert!(!stopped(&kind), "{kind}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_was_objected_to_is_not_asked(pool: PgPool) {
    let w = World::new(pool).await;
    w.run("UPDATE people.person_contact SET value = 'stranger@example.com' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Ada')").await;
    w.run("UPDATE members.email_change SET objected_at = now()").await;
    w.run("UPDATE people.person_contact SET value = 'ada@example.com' WHERE value = 'stranger@example.com'").await;
    let asked = "SELECT count(*) FROM members.email_change WHERE 'stranger@example.com' = ANY(before)";
    assert_eq!(w.count(asked).await, 0);
    // Once staff said that it is the right one, it is told like any other.
    w.run("UPDATE people.person_contact SET value = 'stranger@example.com' WHERE value = 'ada@example.com' AND person_id = (SELECT id FROM people.person WHERE first_name = 'Ada')").await;
    w.run("UPDATE members.email_change SET settled_at = now(), settled_by = '{}'").await;
    w.run("UPDATE people.person_contact SET value = 'third@example.com' WHERE value = 'stranger@example.com'").await;
    assert_eq!(w.count(asked).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_message_that_cannot_be_sent_stops_no_other(pool: PgPool) {
    let w = World::new(pool).await;
    w.run("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES (gen_random_uuid(), 'Cal', 'Moss', '1981-02-03')").await;
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'cal@example.com' FROM people.person WHERE first_name = 'Cal'").await;
    w.run("UPDATE people.person_contact SET value = 'ada.new@example.com' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Ada')").await;
    w.run("UPDATE people.person_contact SET value = 'cal.new@example.com' WHERE value = 'cal@example.com'").await;
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM members.email_change ORDER BY made_at").fetch_all(&w.app.pool).await.unwrap();
    // Something is in the way of the first.
    let there = format!("mail/{}-0.txt", ids[0]);
    w.app.files.put(&format!("{there}/x"), vec![]).await.unwrap();
    w.app.publish().await;
    assert!(w.app.files.get(&format!("mail/{}-0.txt", ids[1])).await.unwrap().is_some(), "the second is told");
    let untold = "SELECT count(*) FROM members.email_change WHERE told_at IS NULL";
    assert_eq!(w.count(untold).await, 1);
    // A program that stopped halfway leaves one that was taken and never sent. It is taken up again.
    let harbor::files::Files::Folder(dir) = &w.app.files else { panic!() };
    std::fs::remove_dir_all(dir.join(&there)).unwrap();
    w.run("UPDATE members.email_change SET taken_at = now() - interval '6 minutes' WHERE told_at IS NULL").await;
    w.app.publish().await;
    assert!(w.app.files.get(&there).await.unwrap().is_some());
    assert_eq!(w.count(untold).await, 0);
}

// ------------------------------------------------------------ rights over a child

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_are_given_only_by_a_club_that_knows_both(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, ben) = (person(&w, "Ada").await, person(&w, "Ben").await);
    let north: Uuid = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&w.app.pool).await.unwrap();
    let south: Uuid = "0190a000-0000-7000-8000-00000000000b".parse().unwrap();
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('0190a000-0000-7000-8000-00000000000b', 'Tidewater South', 'America/New_York', 'USD', 'US')").await;
    for (who, club) in [(ada, north), (ben, south)] {
        sqlx::query("UPDATE people.person SET home_club_id = $2 WHERE id = $1").bind(who).bind(club).execute(&w.app.pool).await.unwrap();
    }
    let all = w.staff().await;
    let made = all.post("/v1/relationships", json!({ "from_person_id": ada, "to_person_id": ben, "kind": "guardian", "rights": ["view"] })).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let path = format!("/v1/relationships/{}", made.body["id"].as_str().unwrap());
    let desk = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![north]))]).await;
    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT platform.today(NULL)").fetch_one(&w.app.pool).await.unwrap();
    let (long, soon) = (today + chrono::Days::new(300), today + chrono::Days::new(20));
    let version = async || {
        sqlx::query_scalar::<_, i32>("SELECT version FROM people.relationship WHERE from_person_id = $1").bind(ada).fetch_one(&w.app.pool).await.unwrap()
    };
    let change = async |who: &Browser, rights: Value, until: Value| {
        who.send("PATCH", &path, Some(version().await.into()), Some(json!({ "rights": rights, "ends_on": until }))).await
    };
    assert_eq!(change(&desk, json!(["view", "pay_for"]), Value::Null).await.status, 404, "another right");
    // Less of it is easy.
    assert_eq!(change(&desk, json!(["view"]), json!(soon)).await.status, 200);
    assert_eq!(change(&desk, json!(["view"]), json!(long)).await.status, 404, "a later end");
    assert_eq!(change(&desk, json!(["view"]), Value::Null).await.status, 404, "no end");
    assert_eq!(desk.send("POST", &format!("{path}/end"), Some(version().await.into()), Some(json!({}))).await.status, 200);
    assert_eq!(change(&desk, json!(["view"]), json!(soon)).await.status, 404, "one that is over");
    // Whoever knows both may, right after signing in. A program never.
    let key = with_key(&w.app, &["people.read", "people.write"])
        .await
        .with("idempotency-key", common::A_NEW_KEY)
        .with("if-match", &format!("\"{}\"", version().await));
    assert_eq!(key.send("PATCH", &path, Some(json!({ "rights": ["view"], "ends_on": null }))).await.status, 403);
    let endless = change(&all, json!(["view"]), Value::Null).await;
    assert_eq!((endless.status.as_u16(), &endless.body["ends_on"]), (200, &Value::Null), "{}", endless.body);
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(change(&all, json!(["view", "book_for"]), Value::Null).await.body["type"], "prove_again");
    assert_eq!(all.post("/v1/relationships", json!({ "from_person_id": ada, "to_person_id": ben, "kind": "caregiver" })).await.body["type"], "prove_again");
    assert_eq!(change(&all, json!(["view"]), json!(soon)).await.status, 200, "less needs nothing");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn leaving_a_household_can_end_rights_over_a_child(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, ben, staff) = (person(&w, "Ada").await, person(&w, "Ben").await, w.staff().await);
    let home = staff.post("/v1/households", json!({ "name": "Moss", "person_id": ben })).await.body;
    let path = format!("/v1/households/{}/people", home["id"].as_str().unwrap());
    let home = staff.send("POST", &path, home["version"].as_i64(), Some(json!({ "person_id": ada, "role": "partner" }))).await.body;
    let place = home["people"].as_array().unwrap().iter().find(|p| p["person_id"] == json!(ada)).unwrap().clone();
    let tie = staff.post("/v1/relationships", json!({ "from_person_id": ada, "to_person_id": ben, "kind": "guardian" })).await.body;
    let leave = format!("/v1/household-people/{}/leave", place["id"].as_str().unwrap());
    let r = staff.send("POST", &leave, place["version"].as_i64(), Some(json!({ "end_ties": [Uuid::now_v7()] }))).await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = staff.send("POST", &leave, place["version"].as_i64(), Some(json!({ "end_ties": [tie["id"]] }))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let ada = w.sign_in(ADA, None).await;
    let client = Client::new(&w.app).with("authorization", &format!("Bearer {}", text(&ada, "access_token")));
    assert_eq!(client.get("/v1/me/household").await.body, json!([]));
}

// ---------------------------------------------------- what ends, and what is left

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_that_failed_leaves_no_sign_in(pool: PgPool) {
    let w = World::new(pool).await;
    let code = w.code(ADA, &[]).await["code"].clone();
    let wrong = "x".repeat(43);
    let thief = Device::new();
    let proof = thief.proof("POST", "/v1/oauth/token", json!({}));
    let fields = [("grant_type", "authorization_code"), ("code", code.as_str()), ("redirect_uri", BACK), ("code_verifier", wrong.as_str())];
    assert_eq!(w.token(&[("dpop", &proof)], &fields).await.status, 400);
    assert_eq!(w.count(LIVE).await, 0);
    assert_eq!(w.count("SELECT count(*) FROM members.session WHERE ended_at IS NULL").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_companys_app_knows_only_its_own_sign_ins(pool: PgPool) {
    let mut w = World::new(pool).await;
    let first = w.sign_in(ADA, None).await;
    let first_id: Uuid = sqlx::query_scalar("SELECT id FROM members.session").fetch_one(&w.app.pool).await.unwrap();
    (w.id, w.key) = w.site("Partner").await;
    let theirs = w.sign_in(ADA, None).await;
    sqlx::query("UPDATE members.app SET run_by = 'Example Fitness' WHERE id = $1").bind(w.id).execute(&w.app.pool).await.unwrap();
    let as_app = |tokens: &Value| Client::new(&w.app).with("authorization", &format!("Bearer {}", text(tokens, "access_token")));
    let seen = as_app(&theirs).get("/v1/me/sessions").await.body;
    assert_eq!((seen.as_array().unwrap().len(), &seen[0]["app"]), (1, &json!("Partner")), "{seen}");
    assert_eq!(as_app(&theirs).send("DELETE", &format!("/v1/me/sessions/{first_id}"), None).await.status, 404);
    assert_eq!(as_app(&first).get("/v1/me/sessions").await.body.as_array().unwrap().len(), 2, "the club's own app shows them all");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn signing_out_everywhere_ends_a_sign_in_that_is_under_way(pool: PgPool) {
    let w = World::new(pool).await;
    let page = w.open(&[]).await;
    let offered = page.by_code(ADA).await;
    assert!(offered.status == 200 && offered.text.contains("data-passkey=\"new\""), "{}", offered.text);
    let staff = w.staff().await;
    assert_eq!(staff.send("DELETE", &format!("/v1/people/{}/sign-ins", person(&w, "Ada").await), None, None).await.status, 204);
    assert_eq!(page.post("/v1/oauth/go-on", &[]).await.status, 400);
    assert_eq!(w.count("SELECT count(*) FROM members.session").await, 0);
    w.sign_in(ADA, None).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn records_of_people_who_were_offered_a_passkey_can_be_made_one(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    let gone = second(&w, OTHER).await;
    w.sign_in(ADA, None).await;
    w.sign_in(OTHER, None).await;
    assert_eq!(w.count("SELECT count(*) FROM members.handle").await, 2);
    for table in ["members.password (person_id, email, hash) SELECT id, 'x', '$argon2id$x'", "members.old_password (person_id, tries) SELECT id, 5"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO {table} FROM people.person WHERE last_name = 'Moss' AND first_name LIKE 'Ada%'")))
            .execute(&w.app.pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE members.old_password SET worked_at = now() WHERE person_id = $1").bind(gone).execute(&w.app.pool).await.unwrap();
    w.run("INSERT INTO members.consent (person_id, app_id, scopes) SELECT p.id, a.id, '{profile}' FROM people.person p, members.app a WHERE p.first_name LIKE 'Ada%'").await;
    let r = merge(&staff, ada, gone).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!((w.count(LIVE).await, w.count("SELECT count(*) FROM members.password").await), (0, 0));
    // A password that worked once in the other system never works again.
    assert_eq!(w.count("SELECT count(*) FROM members.old_password WHERE worked_at IS NOT NULL").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_app_is_ended_by_somebody_who_just_signed_in(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    let r = staff.send("DELETE", &format!("/v1/apps/{}", w.id), None, None).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("prove_again")), "{}", r.body);
}

/// Shared email, one with a password, and the club switched passwords off.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_way_that_is_switched_off_asks_for_nothing(pool: PgPool) {
    let w = World::new(pool).await;
    second(&w, ADA).await;
    let ada = person(&w, "Ada").await;
    sqlx::query("INSERT INTO members.password (person_id, email, hash) VALUES ($1, $2, '$argon2id$x')").bind(ada).bind(ADA).execute(&w.app.pool).await.unwrap();
    let strong = async || sqlx::query_scalar::<_, bool>("SELECT members.strong($1, $2, '{email}')").bind(ada).bind(ADA).fetch_one(&w.app.pool).await.unwrap();
    w.run("UPDATE members.setting SET password = 'alone'").await;
    assert!(!strong().await);
    w.run("UPDATE members.setting SET password = 'off'").await;
    assert!(strong().await);
    sqlx::query("INSERT INTO members.passkey (id, person_id, email, credential_id, passkey) VALUES (gen_random_uuid(), $1, $2, 'x', '{}')")
        .bind(ada)
        .bind(ADA)
        .execute(&w.app.pool)
        .await
        .unwrap();
    assert!(!strong().await);
    w.run("UPDATE members.setting SET passkeys = false").await;
    assert!(strong().await);
}

// -------------------------------------------------------- how requests are counted

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_home_counts_as_one_address(pool: PgPool) {
    use axum::body::Body;
    use tower::ServiceExt;
    let w = World::new(pool).await;
    w.run("DELETE FROM members.rate").await;
    // Counted by the minute. When a new one begins on the way, more than 60 of these still fall into one of the two.
    let mut last = 0;
    for n in 0..121 {
        let mut r = axum::http::Request::get("/v1/oauth/not-me?token=x").body(Body::empty()).unwrap();
        r.extensions_mut().insert(harbor::address::Address(format!("2001:db8:1:2::{n:x}")));
        last = harbor::app::behind(crate::common::program(&w.app).await, std::sync::Arc::new(harbor::developer::parts::NotYet))
            .oneshot(r)
            .await
            .unwrap()
            .status()
            .as_u16();
        if last == 429 {
            break;
        }
    }
    assert_eq!(last, 429);
    let mut r = axum::http::Request::get("/v1/oauth/not-me?token=x").body(Body::empty()).unwrap();
    r.extensions_mut().insert(harbor::address::Address("2001:db8:1:3::1".into()));
    assert_eq!(
        harbor::app::behind(crate::common::program(&w.app).await, std::sync::Arc::new(harbor::developer::parts::NotYet)).oneshot(r).await.unwrap().status(),
        400,
        "the neighbours are not stopped"
    );
}

// ------------------------------------------------- emails at more than one club

const SOUTH: &str = "0190a000-0000-7000-8000-00000000000b";

/// Ada belongs to the first club, and pays at a second one.
async fn at_two_clubs(w: &World) -> (Uuid, Uuid) {
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('0190a000-0000-7000-8000-00000000000b', 'Tidewater South', 'America/New_York', 'USD', 'US')").await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club WHERE name = 'Tidewater North')").await;
    w.run("INSERT INTO billing.account (id, person_id, club_id, currency) SELECT gen_random_uuid(), id, '0190a000-0000-7000-8000-00000000000b', 'USD' FROM people.person WHERE first_name = 'Ada'").await;
    let north = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater North'").fetch_one(&w.app.pool).await.unwrap();
    (north, SOUTH.parse().unwrap())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_is_changed_by_somebody_at_every_club_that_knows_them(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = person(&w, "Ada").await;
    let (north, south) = at_two_clubs(&w).await;
    w.run("INSERT INTO platform.role (name, permissions) VALUES ('Looks things up', '{people.read}')").await;
    let one = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![north]))]).await;
    let sees = Browser::staff(&w.app, "kim@example.com", &[("Front desk", Some(vec![north])), ("Looks things up", Some(vec![south]))]).await;
    let both = Browser::staff(&w.app, "lou@example.com", &[("Front desk", Some(vec![north, south]))]).await;
    let put = async |who: &Browser| {
        let at = who.get(&format!("/v1/people/{ada}")).await.body["version"].as_i64();
        who.send("PUT", &format!("/v1/people/{ada}/email"), at, Some(json!({ "email": OTHER, "how": "Came with a passport" }))).await
    };
    let says = async |who: &Browser| {
        let r = put(who).await;
        assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("other_club")), "{}", r.body);
        r.body["detail"].as_str().unwrap().to_string()
    };
    let blind = says(&one).await;
    assert!(blind.contains("another club") && !blind.contains("South"), "{blind}");
    assert!(says(&sees).await.contains("Tidewater South"));
    assert_eq!(w.count("SELECT count(*) FROM members.email_change").await, 0);
    let r = put(&both).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_row_that_becomes_somebody_elses_does_not_hide_an_email(pool: PgPool) {
    let w = World::new(pool).await;
    let people = "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,2016-05-06\nP3,Cal,Moss,1981-02-03\n";
    let load = async |contacts: &str| {
        let contacts = format!("id,person_id,kind,value,is_primary\n{contacts}E2,P2,email,{ADA},true\n");
        let done = imports::run_folder(&w.app, &folder(&[("people", people), ("contacts", &contacts)]), "x", true, &actor()).await.unwrap();
        assert_eq!(serde_json::to_value(&done).unwrap()["state"], "done");
    };
    let to_ada = |all: Vec<(String, Vec<String>)>| all.into_iter().any(|(email, before)| email == OTHER && before.contains(&ADA.to_string()));
    let own = format!("E1,P1,email,{ADA},true\n");
    // In one import, whoever or whatever the row is now.
    for row in [format!("E1,P3,email,{ADA},true\n"), "E1,P1,phone,+1 212 555 0142,true\n".into()] {
        load(&own).await;
        w.run("DELETE FROM members.email_change").await;
        load(&format!("{row}E9,P1,email,{OTHER},true\n")).await;
        assert!(to_ada(told(&w).await), "{row}");
        w.run("DELETE FROM people.person_contact").await;
        w.run("DELETE FROM platform.import_record WHERE file = 'contacts'").await;
    }
    // In two, one after the other.
    load(&own).await;
    w.run("DELETE FROM members.email_change").await;
    load(&format!("E1,P3,email,{ADA},true\n")).await;
    load(&format!("E1,P3,email,{ADA},true\nE9,P1,email,{OTHER},true\n")).await;
    assert!(to_ada(told(&w).await));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn settling_one_changed_email_settles_all_of_them(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    let gone = second(&w, OTHER).await;
    assert_eq!(merge(&staff, ada, gone).await.status, 200);
    assert_eq!(told(&w).await.len(), 2);
    w.run("UPDATE members.email_change SET objected_at = now()").await;
    let one: Uuid = sqlx::query_scalar("SELECT id FROM members.email_change LIMIT 1").fetch_one(&w.app.pool).await.unwrap();
    let settle = format!("/v1/email-changes/{one}/settle");
    assert_eq!(staff.post(&settle, json!({ "how": "Came with a passport" })).await.body["type"], "still_there");
    assert_eq!(staff.post(&settle, json!({ "how": "Came with a passport", "theirs": true })).await.status, 204);
    let sql = "SELECT after - 'with_id' FROM platform.audit_log WHERE action = 'person.email_settled'";
    let written: Value = sqlx::query_scalar(sql).fetch_one(&w.app.pool).await.unwrap();
    let email: String = sqlx::query_scalar("SELECT email FROM members.email_change WHERE id = $1").bind(one).fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(written, json!({ "reason": "Came with a passport", "email": email, "theirs": true }));
    assert_eq!(staff.get("/v1/email-changes").await.body, json!([]));
    w.sign_in(ADA, None).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_try_sends_the_same_link(pool: PgPool) {
    let w = World::new(pool).await;
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'ada.too@example.com' FROM people.person WHERE first_name = 'Ada'").await;
    w.run("DELETE FROM members.email_change").await;
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'stranger@example.com' FROM people.person WHERE first_name = 'Ada'").await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM members.email_change").fetch_one(&w.app.pool).await.unwrap();
    // The second of the two cannot be reached.
    w.app.files.put(&format!("mail/{id}-1.txt/x"), vec![]).await.unwrap();
    w.app.publish().await;
    let link = async |n: usize| {
        let mail = String::from_utf8(w.app.files.get(&format!("mail/{id}-{n}.txt")).await.unwrap().unwrap()).unwrap();
        mail.split("token=").nth(1).unwrap().trim().to_string()
    };
    let first = link(0).await;
    let harbor::files::Files::Folder(dir) = &w.app.files else { panic!() };
    std::fs::remove_dir_all(dir.join(format!("mail/{id}-1.txt"))).unwrap();
    w.run("UPDATE members.email_change SET taken_at = now() - interval '6 minutes'").await;
    w.app.publish().await;
    assert_eq!((link(0).await, link(1).await), (first.clone(), first.clone()));
    let kept: String = sqlx::query_scalar("SELECT to_jsonb(c)::text FROM members.email_change c").fetch_one(&w.app.pool).await.unwrap();
    assert!(!kept.contains(&first), "it is kept no longer than that");
    assert_eq!(w.call("POST", "/v1/oauth/not-me", &[], Some(&[("token", &first)])).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_see_the_sign_ins_of_somebody_who_is_kept_out(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    w.sign_in(ADA, None).await;
    let path = format!("/v1/people/{ada}/sign-ins");
    assert_eq!(staff.get(&path).await.body[0]["blocked"], false);
    w.run("INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) SELECT gen_random_uuid(), id, '{sign_in}', 'x', platform.today(NULL), '{}' FROM people.person WHERE first_name = 'Ada'").await;
    assert_eq!((staff.get(&path).await.body[0]["blocked"].as_bool(), w.count(LIVE).await), (Some(true), 0));
    assert_eq!(staff.send("DELETE", &path, None, None).await.status, 204);
    assert_eq!(staff.get(&path).await.body, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn any_website_may_read_how_to_sign_in(pool: PgPool) {
    let w = World::new(pool).await;
    let ask = async |path: &str| w.call("GET", path, &[("origin", "https://elsewhere.example.com")], None).await.headers;
    let headers = ask("/.well-known/oauth-authorization-server").await;
    assert_eq!(headers["access-control-allow-origin"], "*");
    assert!(!headers.contains_key("access-control-allow-credentials"));
    // Also when there is nothing to say yet, which is what an app looks for.
    w.run("UPDATE members.setting SET address = NULL").await;
    assert_eq!(ask("/.well-known/oauth-authorization-server").await["access-control-allow-origin"], "*");
    assert!(!ask("/v1/session").await.contains_key("access-control-allow-origin"));
}

// ------------------------------------------------- birth dates, and moving house

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whatever_makes_an_adult_of_somebody_takes_a_person(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, ben, staff) = (person(&w, "Ada").await, person(&w, "Ben").await, w.staff().await);
    let key = with_key(&w.app, &["people.read", "people.write"]).await;
    let send = async |method: &str, path: &str, version: i64, body: Value| {
        let me =
            Client { app: w.app.clone(), headers: key.headers.clone() }.with("idempotency-key", common::A_NEW_KEY).with("if-match", &format!("\"{version}\""));
        let r = me.send(method, path, Some(body)).await;
        (r.status.as_u16(), r.body["type"].as_str().unwrap_or_default().to_string())
    };
    let version = async |who: Uuid| {
        sqlx::query_scalar::<_, i32>("SELECT version FROM people.person WHERE id = $1").bind(who).fetch_one(&w.app.pool).await.unwrap() as i64
    };
    let change = async |who: Uuid, body: Value| send("PATCH", &format!("/v1/people/{who}"), version(who).await, body).await;
    let no = (403, "forbidden".to_string());
    // One that is set, whoever it is, and also taking it away.
    assert_eq!(change(ben, json!({ "birth_date": "2001-05-06" })).await, no);
    assert_eq!(change(ada, json!({ "birth_date": "1981-02-03" })).await, no);
    assert_eq!(change(ada, json!({ "birth_date": "" })).await, no);
    assert_eq!(change(ada, json!({ "birth_date": "1980-02-03", "first_name": "Adah" })).await.0, 200, "the same one");
    // An empty one, as long as it opens nothing.
    w.run("UPDATE people.person SET birth_date = NULL").await;
    assert_eq!(change(ada, json!({ "birth_date": "1980-02-03" })).await.0, 200);
    w.run("UPDATE people.person SET category = 'Junior' WHERE first_name = 'Ben'").await;
    assert_eq!(change(ben, json!({ "birth_date": "2001-05-06" })).await, no);
    assert_eq!(change(ben, json!({ "category": "Regular" })).await, no);
    let adult = format!("/v1/people/{ben}/adult");
    assert_eq!(send("PUT", &adult, 1, json!({ "adult": true, "how": "x" })).await, no);
    assert_eq!(send("PUT", &adult, 1, json!({ "adult": null, "how": "x" })).await, no);
    assert_eq!(send("PUT", &adult, 1, json!({ "adult": false, "how": "x" })).await.0, 200);
    // Another role in the household, and being the last one left in it.
    w.run("UPDATE people.person SET category = NULL, adult_said = NULL WHERE first_name = 'Ben'").await;
    let home = staff.post("/v1/households", json!({ "name": "Moss", "person_id": ada })).await.body;
    let path = format!("/v1/households/{}/people", home["id"].as_str().unwrap());
    let home = staff.send("POST", &path, home["version"].as_i64(), Some(json!({ "person_id": ben, "role": "child" }))).await.body;
    let place = |who: Uuid| home["people"].as_array().unwrap().iter().find(|p| p["person_id"] == json!(who)).unwrap().clone();
    let (child, adult_one) = (place(ben), place(ada));
    let at = |p: &Value| p["version"].as_i64().unwrap();
    assert_eq!(send("PATCH", &format!("/v1/household-people/{}", child["id"].as_str().unwrap()), at(&child), json!({ "role": "other" })).await, no);
    assert_eq!(send("POST", &format!("/v1/household-people/{}/leave", adult_one["id"].as_str().unwrap()), at(&adult_one), json!({})).await, no);
    // Somebody at a screen that was left open signs in again first.
    let patch = async || staff.send("PATCH", &format!("/v1/people/{ben}"), Some(version(ben).await), Some(json!({ "birth_date": "2001-05-06" }))).await;
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(patch().await.body["type"], "prove_again");
    w.run("UPDATE platform.staff_session SET proved_at = now()").await;
    assert_eq!(patch().await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn moving_to_another_household_can_end_rights_too(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, ben, staff) = (person(&w, "Ada").await, person(&w, "Ben").await, w.staff().await);
    let tie = async |kind: &str| staff.post("/v1/relationships", json!({ "from_person_id": ada, "to_person_id": ben, "kind": kind })).await.body["id"].clone();
    let (first, other) = (tie("guardian").await, tie("caregiver").await);
    let rights = "SELECT count(*) FROM people.relationship WHERE rights <> '{}'";
    let cal = second(&w, OTHER).await;
    let home = staff.post("/v1/households", json!({ "name": "Moss", "person_id": cal })).await.body;
    let path = format!("/v1/households/{}/people", home["id"].as_str().unwrap());
    let foreign = json!({ "person_id": ada, "role": "partner", "leave_others": true, "end_ties": [Uuid::now_v7()] });
    assert_eq!(staff.send("POST", &path, home["version"].as_i64(), Some(foreign)).await.status, 404);
    let body = json!({ "person_id": ada, "role": "partner", "leave_others": true, "end_ties": [first] });
    let r = staff.send("POST", &path, home["version"].as_i64(), Some(body)).await;
    assert_eq!((r.status.as_u16(), w.count(rights).await), (201, 1), "{}", r.body);
    // And into one of their own.
    let r = staff.post("/v1/households", json!({ "name": "New", "person_id": ada, "leave_others": true, "end_ties": [other] })).await;
    assert_eq!((r.status.as_u16(), w.count(rights).await), (201, 0), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_is_changed_only_where_the_children_are_known_too(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, ben) = (person(&w, "Ada").await, person(&w, "Ben").await);
    let (north, south): (Uuid, Uuid) = (sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&w.app.pool).await.unwrap(), SOUTH.parse().unwrap());
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('0190a000-0000-7000-8000-00000000000b', 'Tidewater South', 'America/New_York', 'USD', 'US')").await;
    for (who, club) in [(ada, north), (ben, south)] {
        sqlx::query("UPDATE people.person SET home_club_id = $2 WHERE id = $1").bind(who).bind(club).execute(&w.app.pool).await.unwrap();
    }
    let staff = w.staff().await;
    let tie = json!({ "from_person_id": ada, "to_person_id": ben, "kind": "guardian", "rights": ["view"] });
    let tie = staff.post("/v1/relationships", tie).await.body;
    let one = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![north]))]).await;
    let both = Browser::staff(&w.app, "lou@example.com", &[("Front desk", Some(vec![north, south]))]).await;
    let put = async |who: &Browser, email: &str| {
        let at = who.get(&format!("/v1/people/{ada}")).await.body["version"].as_i64();
        let r = who.send("PUT", &format!("/v1/people/{ada}/email"), at, Some(json!({ "email": email, "how": "Came with a passport" }))).await;
        (r.status.as_u16(), r.body["type"].as_str().unwrap_or_default().to_string())
    };
    assert_eq!(put(&one, OTHER).await, (403, "other_club".into()));
    assert_eq!(put(&both, OTHER).await.0, 200);
    // Once they act for nobody there, their own club is enough.
    let end = format!("/v1/relationships/{}/end", tie["id"].as_str().unwrap());
    assert_eq!(staff.send("POST", &end, tie["version"].as_i64(), Some(json!({}))).await.status, 200);
    assert_eq!(put(&one, "third@example.com").await.0, 200);
}

/// Ada's email is another one now, and whoever has the old one was told or not.
async fn changed(w: &World) -> Uuid {
    w.run("UPDATE people.person_contact SET value = 'stranger@example.com' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Ada')").await;
    sqlx::query_scalar("SELECT id FROM members.email_change").fetch_one(&w.app.pool).await.unwrap()
}

async fn link(w: &World, id: Uuid) -> String {
    let mail = String::from_utf8(w.app.files.get(&format!("mail/{id}-0.txt")).await.unwrap().unwrap()).unwrap();
    mail.split("token=").nth(1).unwrap().trim().to_string()
}

const TOKENS: &str = "SELECT count(*) FROM members.email_change WHERE object_token IS NOT NULL";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_see_a_change_that_harbor_cannot_tell_anybody(pool: PgPool) {
    let mut w = World::new(pool).await;
    let id = changed(&w).await;
    // A store that keeps no messages, as where no way to send them is set up.
    w.app.files = harbor::files::Files::Within { files: Box::new(w.app.files.clone()), place: "one".into(), kinds: &["imports"] };
    let listed = w.staff().await.get("/v1/email-changes").await.body;
    assert_eq!((listed[0]["id"].as_str(), listed[0]["not_sent"].as_bool()), (Some(id.to_string().as_str()), Some(true)), "{listed}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_link_works_for_thirty_days_from_when_it_was_sent(pool: PgPool) {
    let w = World::new(pool).await;
    let id = changed(&w).await;
    w.app.publish().await;
    let token = link(&w, id).await;
    let page = format!("/v1/oauth/not-me?token={token}");
    let ask = async || w.call("GET", &page, &[], None).await.status;
    w.run("UPDATE members.email_change SET made_at = now() - interval '40 days', taken_at = now() - interval '29 days', told_at = now() - interval '29 days'")
        .await;
    assert_eq!(ask().await, 200, "it was sent late");
    w.run("UPDATE members.email_change SET told_at = now() - interval '31 days'").await;
    assert_eq!(ask().await, 400);
    assert_eq!(w.call("POST", "/v1/oauth/not-me", &[], Some(&[("token", &token)])).await.status, 400);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_link_is_kept_no_longer_than_it_is_needed(pool: PgPool) {
    let w = World::new(pool).await;
    let id = changed(&w).await;
    // It cannot be delivered, so it is kept for the next try.
    w.app.files.put(&format!("mail/{id}-0.txt/x"), vec![]).await.unwrap();
    w.app.publish().await;
    assert_eq!(w.count(TOKENS).await, 1);
    let settle = format!("/v1/email-changes/{id}/settle");
    assert_eq!(w.staff().await.post(&settle, json!({ "how": "Came with a passport" })).await.status, 204);
    assert_eq!(w.count(TOKENS).await, 0, "settled");
    let again = async || {
        w.run("UPDATE members.email_change SET settled_at = NULL, settled_by = NULL, object_token = 'x', tries = 3, taken_at = now() - interval '1 day'").await
    };
    again().await;
    w.run("UPDATE members.email_change SET tries = 7").await;
    w.app.publish().await;
    assert_eq!((w.count(TOKENS).await, w.count("SELECT tries::bigint FROM members.email_change").await), (0, 8), "after the last try");
    // The nightly round takes away what a program that stopped halfway left: in the last try, or thirty days ago.
    for left in [
        "UPDATE members.email_change SET tries = 8",
        "UPDATE members.email_change SET told_at = now() - interval '31 days', taken_at = now() - interval '31 days'",
    ] {
        again().await;
        w.run(left).await;
        crate::common::program(&w.app).await.run(harbor::app::Job::Tidy, None).await.unwrap();
        assert_eq!(w.count(TOKENS).await, 0, "{left}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_see_which_sign_ins_are_not_tied_to_the_device(pool: PgPool) {
    let w = World::new(pool).await;
    let (ada, staff) = (person(&w, "Ada").await, w.staff().await);
    w.sign_in(ADA, None).await;
    w.sign_in(ADA, Some(&Device::new())).await;
    let list = staff.get(&format!("/v1/people/{ada}/sign-ins")).await.body;
    assert_eq!(list.as_array().unwrap().iter().filter(|s| s["tied"] == false).count(), 1, "{list}");
    let app = staff.get("/v1/apps").await.body[0].clone();
    assert_eq!((app["signed_in"].as_i64(), app["not_tied"].as_i64()), (Some(2), Some(1)), "{app}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_app_without_a_secret_keeps_its_sign_ins_tied(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let made = staff.post("/v1/apps", json!({ "name": "Phone", "origins": [], "redirects": [BACK], "scopes": ["profile"] })).await.body;
    let path = format!("/v1/apps/{}", made["id"].as_str().unwrap());
    let loosen = async || {
        let now = staff.get(&format!("{path}/proof")).await.body;
        staff.send("PUT", &format!("{path}/proof"), now["version"].as_i64(), Some(json!({ "needs_key": false }))).await
    };
    let r = loosen().await;
    assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some("needs_key")), "{}", r.body);
    let at = staff.get(&format!("{path}/proof")).await.body["version"].as_i64();
    let secret = staff.send("POST", &format!("{path}/secret"), at, Some(json!({}))).await;
    assert!(secret.status.is_success(), "{}", secret.body);
    assert_eq!(loosen().await.body["needs_key"], false);
}

/// Staff settle a changed email while somebody objects to it. One of them waits for the other, and nothing is settled unseen.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_objection_that_arrives_while_staff_settle_is_not_lost(pool: PgPool) {
    let w = World::new(pool).await;
    let (id, staff) = (changed(&w).await, w.staff().await);
    let mut other = w.app.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM people.person WHERE first_name = 'Ada' FOR UPDATE").execute(&mut *other).await.unwrap();
    let objects = async {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        sqlx::query("UPDATE members.email_change SET objected_at = now()").execute(&mut *other).await.unwrap();
        other.commit().await.unwrap();
    };
    let path = format!("/v1/email-changes/{id}/settle");
    let (settled, ()) = tokio::join!(staff.post(&path, json!({ "how": "Came with a passport" })), objects);
    assert_eq!(settled.body["type"], "still_there", "{}", settled.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_app_ties_sign_ins_to_the_device_once_the_address_is_saved(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let needs = async |name: &str| {
        let made = staff.post("/v1/apps", json!({ "name": name, "origins": [], "redirects": [BACK], "scopes": ["profile"] })).await;
        assert_eq!(made.status, 201, "{}", made.body);
        staff.get(&format!("/v1/apps/{}/proof", made.body["id"].as_str().unwrap())).await.body["needs_key"].as_bool()
    };
    assert_eq!(needs("After").await, Some(true));
    w.run("UPDATE members.setting SET address = NULL").await;
    assert_eq!(needs("Before").await, Some(false));
    let told: Vec<Value> = sqlx::query_scalar(
        "SELECT after -> 'needs_key' FROM platform.audit_log WHERE action = 'app.added' AND after ->> 'name' IN ('After', 'Before') ORDER BY id",
    )
    .fetch_all(&w.app.pool)
    .await
    .unwrap();
    assert_eq!(told, vec![json!(true), json!(false)]);
}
