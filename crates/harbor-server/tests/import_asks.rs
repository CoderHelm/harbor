//! Rights over somebody and birth dates that come in files wait for a person, unless a person who may decide brings them.
#![allow(clippy::unwrap_used)]

mod common;

use common::members::{World, text};
use common::{A_NEW_KEY, Browser, Client, Reply, folder, with_key};
use harbor::app::Job;
use harbor::imports;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PEOPLE: &str = "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,2016-05-06\n";
const TIE: &str = "id,from_person_id,to_person_id,kind,rights,starts_on,ends_on\n";
const LOADS: &[&str] = &["imports.run", "people.read", "people.write"];
const GROWN: &str = "SELECT count(*) FROM people.person p WHERE first_name = 'Cal' AND people.is_adult(p)";

async fn key(w: &World) -> Client {
    with_key(&w.app, LOADS).await.with("idempotency-key", A_NEW_KEY)
}

/// Sends files and has them checked, and gives back their import.
async fn check(w: &World, me: &Client, files: &[(&str, &str)]) -> String {
    let zip = imports::zip_up(&folder(files)).unwrap();
    let made = me.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "all.zip", "size": zip.len() }] }))).await;
    let id = made.body["id"].as_str().unwrap().to_string();
    w.app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
    assert_eq!(me.send("POST", &format!("/v1/imports/{id}/check"), None).await.status, 202);
    w.app.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    id
}

async fn load(w: &World, me: &Client, id: &str, overwrite: bool) -> Value {
    let asked = me.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({ "overwrite": overwrite }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    w.app.run(Job::Load(id.parse().unwrap()), None).await.unwrap();
    let done = me.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!((done["state"].as_str(), done["reconcile"]["agrees"].as_bool()), (Some("done"), Some(true)), "{done}");
    done
}

async fn bring(w: &World, me: &Client, files: &[(&str, &str)]) -> (String, Value) {
    let id = check(w, me, files).await;
    let done = load(w, me, &id, false).await;
    (id, done)
}

/// Somebody who runs Harbor, through the same calls as a key.
fn browser(w: &World, who: &Browser) -> Client {
    Client::new(&w.app).with("cookie", &format!("harbor={}", who.token())).with("x-harbor-request", "1").with("idempotency-key", A_NEW_KEY)
}

async fn person(w: &World, first: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = $1").bind(first).fetch_one(&w.app.pool).await.unwrap()
}

/// Who did it, what it says and whom it is about, of one kind of entry in the log.
async fn log(w: &World, action: &str) -> Vec<(String, Value, Value)> {
    let sql = "SELECT p.first_name || ' ' || coalesce(l.actor ->> 'kind', ''), coalesce(l.before, 'null'), l.after FROM platform.audit_log l JOIN people.person p ON p.id = l.person_id WHERE l.action = $1 ORDER BY p.first_name, l.id";
    sqlx::query_as(sql).bind(action).fetch_all(&w.app.pool).await.unwrap()
}

async fn waiting(me: &Client, id: &str) -> Vec<(Uuid, String)> {
    let list = me.get(&format!("/v1/imports/{id}/waiting")).await.body;
    let list = list.as_array().cloned().unwrap_or_default();
    list.iter().map(|a| (a["id"].as_str().unwrap().parse().unwrap(), a["says"].as_str().unwrap().into())).collect()
}

async fn settle(who: &Browser, id: &str, asks: &[(Uuid, String)], allow: bool) -> Reply {
    who.post(&format!("/v1/imports/{id}/waiting"), json!({ "ids": asks.iter().map(|a| a.0).collect::<Vec<_>>(), "allow": allow })).await
}

/// The rights Ada holds over Ben.
async fn rights(w: &World) -> Vec<String> {
    let all: Vec<Vec<String>> = sqlx::query_scalar("SELECT rights FROM people.relationship").fetch_all(&w.app.pool).await.unwrap();
    all.concat()
}

async fn born(w: &World, first: &str) -> Option<String> {
    sqlx::query_scalar("SELECT birth_date::text FROM people.person WHERE first_name = $1").bind(first).fetch_one(&w.app.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_that_a_key_brings_wait_for_a_person(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let (id, done) = bring(&w, &key, &[("relationships", &format!("{TIE}R1,P1,P2,guardian,view book_for,,\n"))]).await;
    assert_eq!((rights(&w).await, done["waiting"].as_i64()), (vec![], Some(1)), "everything else is loaded: {done}");
    let ada = w.sign_in("ada@example.com", None).await;
    let member = Client::new(&w.app).with("authorization", &format!("Bearer {}", text(&ada, "access_token")));
    assert_eq!(member.get("/v1/me/household").await.body, json!([]));
    // The tie is there without a right, so Ben counts as a child also without a birth date.
    w.run("UPDATE people.person SET birth_date = NULL WHERE first_name = 'Ben'").await;
    assert_eq!(w.count("SELECT count(*) FROM people.person p WHERE first_name = 'Ben' AND people.is_adult(p)").await, 0);

    let asks = waiting(&key, &id).await;
    assert_eq!(asks[0].1, "Ada Moss can book for and see the details of Ben Moss.");
    // Not a key, and not from a screen that was left open.
    let body = json!({ "ids": [asks[0].0], "allow": true });
    let r = key.send("POST", &format!("/v1/imports/{id}/waiting"), Some(body)).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("forbidden")));
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(settle(&staff, &id, &asks, true).await.body["type"], "prove_again");
    let staff = w.staff().await;
    // Nor somebody whose club does not know them both.
    w.run("INSERT INTO platform.role (name, permissions) VALUES ('Moves data', '{imports.run,people.read}')").await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club) WHERE first_name = 'Ben'").await;
    let north: Uuid = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&w.app.pool).await.unwrap();
    let max = Browser::staff(&w.app, "max@example.com", &[("Moves data", None), ("Front desk", Some(vec![north]))]).await;
    let r = settle(&max, &id, &asks, true).await;
    assert_eq!((r.body["settled"].as_i64(), rights(&w).await), (Some(0), vec![]), "{}", r.body);

    let r = settle(&staff, &id, &asks, true).await;
    assert_eq!((r.status.as_u16(), r.body["settled"].as_i64()), (200, Some(1)), "{}", r.body);
    assert_eq!(rights(&w).await.len(), 2);
    assert_eq!(member.get("/v1/me/household").await.body[0]["first_name"], "Ben");
    assert_eq!(settle(&staff, &id, &asks, true).await.body["settled"], 0, "once");
    let told = w.count("SELECT count(*) FROM platform.audit_log WHERE action = 'relationship.added' AND actor->>'kind' = 'staff'").await;
    assert_eq!(told, 2, "on both of their pages");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn fewer_rights_come_in_at_once_and_more_wait(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let tie = |rights: &str, ends: &str| format!("{TIE}R1,P1,P2,guardian,{rights},2020-01-01,{ends}\n");
    let (first, _) = bring(&w, &key, &[("relationships", &tie("view pay_for", "2040-01-01"))]).await;
    assert_eq!(settle(&staff, &first, &waiting(&key, &first).await, true).await.body["settled"], 1);
    // The same again brings nothing and asks nothing.
    let (again, done) = bring(&w, &key, &[("relationships", &tie("view pay_for", "2040-01-01"))]).await;
    assert_eq!((done["waiting"].as_i64(), done["counts"].to_string().contains("\"updated\":1"), waiting(&key, &again).await.len()), (Some(0), false, 0));
    let (_, done) = bring(&w, &key, &[("relationships", &tie("view", "2039-01-01"))]).await;
    assert_eq!((rights(&w).await, done["waiting"].as_i64()), (vec!["view".to_string()], Some(0)));
    // Another right, no end, and another child: what both allow stands until then.
    for (row, stands) in [
        (tie("view sign_for", "2039-01-01"), vec!["view".to_string()]),
        (tie("view", ""), vec!["view".to_string()]),
        (format!("{TIE}R1,P1,P3,guardian,view,2020-01-01,2039-01-01\n"), vec![]),
    ] {
        let people = format!("{PEOPLE}P3,Cal,Moss,2017-01-01\n");
        let (_, done) = bring(&w, &key, &[("people", &people), ("relationships", &row)]).await;
        assert_eq!((rights(&w).await, done["waiting"].as_i64()), (stands, Some(1)), "{row}");
    }
    assert_eq!(w.count("SELECT count(*) FROM platform.import_ask WHERE settled_at IS NULL").await, 1, "the newest files count");
    // Left out, it stays as it is.
    let id: Uuid = sqlx::query_scalar("SELECT batch_id FROM platform.import_ask WHERE settled_at IS NULL").fetch_one(&w.app.pool).await.unwrap();
    let id = id.to_string();
    assert_eq!(settle(&staff, &id, &waiting(&key, &id).await, false).await.body["settled"], 1);
    assert_eq!((rights(&w).await.len(), waiting(&key, &id).await.len()), (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_changed_here_since_is_not_allowed_over_it(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let (id, _) = bring(&w, &key, &[("relationships", &format!("{TIE}R1,P1,P2,guardian,,,\n"))]).await;
    w.run("UPDATE people.relationship SET rights = '{view}', version = version + 1").await;
    let r = settle(&staff, &id, &waiting(&key, &id).await, true).await;
    assert!(r.body["settled"] == 0 && r.body["refused"][0]["detail"].as_str().unwrap().contains("changed in Harbor since"), "{}", r.body);
    assert_eq!(rights(&w).await, vec!["view"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_who_just_signed_in_brings_everything(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let files = format!("{TIE}R1,P1,P2,guardian,view,,\n");
    let people = PEOPLE.replace("1980-02-03", "1981-02-03");
    let id = check(&w, &me, &[("relationships", &files), ("people", &people)]).await;
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    let r = me.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({}))).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("prove_again")), "{}", r.body);
    w.run("UPDATE platform.staff_session SET proved_at = now()").await;
    let done = load(&w, &me, &id, false).await;
    assert_eq!((done["waiting"].as_i64(), rights(&w).await.len(), born(&w, "Ada").await.as_deref()), (Some(0), 1, Some("1981-02-03")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_birth_date_that_a_key_changes_waits(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let people = PEOPLE.replace("1980-02-03", "1981-02-03").replace("2016-05-06", "2001-05-06") + "P3,Cal,Moss,1990-01-01\n";
    let (id, done) = bring(&w, &key, &[("people", &people)]).await;
    assert_eq!((born(&w, "Ada").await.as_deref(), born(&w, "Ben").await.as_deref()), (Some("1980-02-03"), Some("2016-05-06")));
    assert_eq!((born(&w, "Cal").await.as_deref(), done["waiting"].as_i64()), (Some("1990-01-01"), Some(2)), "somebody new comes with theirs");
    let asks = waiting(&key, &id).await;
    let ben: Vec<_> = asks.iter().filter(|a| a.1.contains("Ben")).cloned().collect();
    assert_eq!(ben[0].1, "Ben Moss was born on 2001-05-06, not on 2016-05-06, so they would be an adult.");
    assert_eq!(settle(&staff, &id, &ben, true).await.body["settled"], 1);
    assert_eq!((born(&w, "Ada").await.as_deref(), born(&w, "Ben").await.as_deref()), (Some("1980-02-03"), Some("2001-05-06")));
    // Harbor still knows the record as the one it loaded.
    let more = people.replace("Ben,Moss", "Ben,Mossy");
    let (_, done) = bring(&w, &key, &[("people", &more)]).await;
    assert!(!done["counts"].to_string().contains("\"kept\":1"), "{done}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_becomes_an_adult_by_a_file_that_a_key_brings(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let people = |more: &str| {
        format!("id,first_name,last_name,birth_date,category,adult_said\nP1,Ada,Moss,1980-02-03,,\nP2,Ben,Moss,2016-05-06,,\nP3,Cal,Moss,{more}\n")
    };
    let homes = "id,name,primary_person_id\nH1,Moss,P1\n";
    let places = |role: &str| format!("id,household_id,person_id,role\nM1,H1,P1,primary\nM2,H1,P3,{role}\n");
    let ties = |kind: &str| format!("{TIE}R1,P1,P3,{kind},view,,\n");
    for (before, after) in [
        (vec![("people", people(",Junior,"))], vec![("people", people(",Adult,"))]),
        (vec![("people", people(",Junior,"))], vec![("people", people(",Junior,true"))]),
        (vec![("people", people(",Junior,"))], vec![("people", people("1990-01-01,Junior,"))]),
        (vec![("people", people(",Junior,"))], vec![("people", people("1990-01-01,Junior,true"))]),
        (
            vec![("people", people(",,")), ("households", homes.into()), ("household_members", places("child"))],
            vec![("people", people(",,")), ("households", homes.into()), ("household_members", places("other"))],
        ),
        (vec![("people", people(",,")), ("relationships", ties("guardian"))], vec![("people", people(",,")), ("relationships", ties("payer"))]),
    ] {
        w.run("TRUNCATE people.household_member, people.household, people.relationship").await;
        w.run("DELETE FROM people.person_external_ref WHERE value = 'P3'").await;
        w.run("DELETE FROM platform.import_record WHERE source_key IN ('P3', 'H1', 'M1', 'M2', 'R1')").await;
        w.run("DELETE FROM people.person WHERE first_name = 'Cal'").await;
        fn files<'a>(all: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
            all.iter().map(|(name, text)| (*name, text.as_str())).collect()
        }
        bring(&w, &key, &files(&before)).await;
        assert_eq!(w.count(GROWN).await, 0, "{before:?}");
        let (id, _) = bring(&w, &key, &files(&after)).await;
        assert_eq!(w.count(GROWN).await, 0, "{after:?}");
        let asks: Vec<_> = waiting(&key, &id).await.into_iter().filter(|a| a.1.starts_with("Cal Moss")).collect();
        assert_eq!(asks.len(), 1, "{after:?}: {asks:?}");
        let r = settle(&staff, &id, &asks, true).await;
        assert_eq!((r.body["settled"].as_i64(), w.count(GROWN).await), (Some(1), 1), "{after:?}: {}", r.body);
        w.run("TRUNCATE platform.import_ask").await;
    }
}

// ------------------------------------------------------ emails of whoever holds rights

const MAIL: &str = "id,person_id,kind,value,is_primary\nE1,P1,email,ada@example.com,true\nE2,P2,email,ada@example.com,true\n";
const THREE: &str = "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,2016-05-06\nP3,Cal,Moss,1981-02-03\n";

/// The emails somebody can sign in with.
async fn emails(w: &World, first: &str) -> Vec<String> {
    let sql = "SELECT value FROM people.person_contact c JOIN people.person p ON p.id = c.person_id WHERE p.first_name = $1 AND c.kind = 'email' AND c.ended_at IS NULL ORDER BY value";
    sqlx::query_scalar(sql).bind(first).fetch_all(&w.app.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_parent_gets_no_email_by_a_file_that_a_key_brings(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    bring(&w, &key, &[("people", THREE)]).await;
    let (ada, ben, cal) = (person(&w, "Ada").await, person(&w, "Ben").await, person(&w, "Cal").await);
    for parent in [ada, cal] {
        let tie = json!({ "from_person_id": parent, "to_person_id": ben, "kind": "guardian", "rights": ["view"] });
        assert_eq!(staff.post("/v1/relationships", tie).await.status, 201);
    }
    // Cal has no email yet. Ada has one, and the same row says another.
    let files = MAIL.replacen("ada@example.com", "ada.new@example.com", 1) + "E3,P3,email,cal@example.com,true\n";
    let (id, done) = bring(&w, &key, &[("people", THREE), ("contacts", &files)]).await;
    assert_eq!((emails(&w, "Cal").await, emails(&w, "Ada").await, done["waiting"].as_i64()), (vec![], vec!["ada@example.com".to_string()], Some(2)));
    for email in ["cal@example.com", "ada.new@example.com"] {
        let page = w.open(&[]).await;
        page.post("/v1/oauth/email", &[("email", email), ("by", "code")]).await;
        assert_eq!(page.mailed().await, None, "{email} opens nothing");
    }
    let asks = waiting(&key, &id).await;
    let says: Vec<&str> = asks.iter().map(|a| a.1.as_str()).collect();
    assert!(says.contains(&"Cal Moss, who acts for Ben Moss, gets the email cal@example.com. They have none now."), "{says:?}");
    assert!(says.contains(&"Ada Moss, who acts for Ben Moss, gets the email ada.new@example.com. Now they have ada@example.com."), "{says:?}");

    let (one, other): (Vec<_>, Vec<_>) = asks.into_iter().partition(|a| a.1.starts_with("Cal"));
    let r = settle(&staff, &id, &one, true).await;
    assert_eq!((r.body["settled"].as_i64(), emails(&w, "Cal").await), (Some(1), vec!["cal@example.com".to_string()]), "{}", r.body);
    w.sign_in("cal@example.com", None).await;
    assert_eq!(settle(&staff, &id, &other, false).await.body["settled"], 1);
    assert_eq!(emails(&w, "Ada").await, vec!["ada@example.com"]);
    // What was allowed is known as the record that was loaded.
    let (_, done) = bring(&w, &key, &[("people", THREE), ("contacts", &(MAIL.to_string() + "E3,P3,email,cal@example.com,true\n"))]).await;
    assert_eq!((done["waiting"].as_i64(), emails(&w, "Cal").await), (Some(0), vec!["cal@example.com".to_string()]), "{done}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_waits_as_long_as_the_rights_themselves_do(pool: PgPool) {
    let w = World::new(pool).await;
    let key = key(&w).await;
    bring(&w, &key, &[("people", THREE)]).await;
    let files = MAIL.to_string() + "E3,P3,email,cal@example.com,true\n";
    let tie = format!("{TIE}R1,P3,P2,guardian,view,,\n");
    bring(&w, &key, &[("people", THREE), ("relationships", &tie)]).await;
    let (_, done) = bring(&w, &key, &[("people", THREE), ("contacts", &files), ("relationships", &tie)]).await;
    assert_eq!((emails(&w, "Cal").await, rights(&w).await), (vec![], vec![]), "{done}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_first_email_that_a_file_brings_leaves_a_trace(pool: PgPool) {
    let w = World::new(pool).await;
    let key = key(&w).await;
    bring(&w, &key, &[("people", THREE)]).await;
    let (id, done) = bring(&w, &key, &[("people", THREE), ("contacts", &(MAIL.to_string() + "E3,P3,email,cal@example.com,true\n"))]).await;
    assert_eq!((emails(&w, "Cal").await, done["waiting"].as_i64()), (vec!["cal@example.com".to_string()], Some(0)));
    let after = json!({ "email": "cal@example.com", "reason": "It came with an import", "with_id": id });
    assert_eq!(log(&w, "person.email_changed").await, vec![("Cal key".to_string(), Value::Null, after)]);
}

// ------------------------------------------------------------------------ who decides

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_whoever_sent_the_files_decides_about_them(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let other = Browser::staff(&w.app, "max@example.com", &[("Administrator", None)]).await;
    let (ivy, max) = (browser(&w, &staff), browser(&w, &other));
    let files = format!("{TIE}R1,P1,P2,guardian,view,,\n");
    for sender in [&key, &max] {
        let id = check(&w, sender, &[("relationships", &files)]).await;
        let done = load(&w, &ivy, &id, false).await;
        assert_eq!((done["waiting"].as_i64(), rights(&w).await, &done["decided_by"]), (Some(1), vec![], &Value::Null));
        assert_eq!(waiting(&ivy, &id).await[0].1, "Ada Moss can see the details of Ben Moss.");
        w.run("TRUNCATE people.relationship, platform.import_ask").await;
        w.run("DELETE FROM platform.import_record WHERE file = 'relationships'").await;
    }
    // Their own, and it is written down on both records who it was.
    let id = check(&w, &ivy, &[("relationships", &files)]).await;
    let done = load(&w, &ivy, &id, false).await;
    assert_eq!((done["waiting"].as_i64(), rights(&w).await, done["decided_by"].is_string()), (Some(0), vec!["view".to_string()], true), "{done}");
    let after = json!({ "title": "Allowed with an import", "says": "Ada Moss can see the details of Ben Moss.", "with_id": id });
    assert_eq!(log(&w, "import.allowed").await, vec![("Ada staff".to_string(), Value::Null, after.clone()), ("Ben staff".to_string(), Value::Null, after)]);
    let by: Vec<(Value, Value)> = sqlx::query_as("SELECT settled_by, wants -> 'rights' FROM platform.import_ask").fetch_all(&w.app.pool).await.unwrap();
    assert_eq!((by.len(), &by[0].0["by"]["kind"], &by[0].0["allowed"], &by[0].1), (1, &json!("staff"), &json!(true), &json!(["view"])));
    let finished: Value = sqlx::query_scalar("SELECT after -> 'decided_by' FROM platform.audit_log WHERE action = 'import.finished' ORDER BY id DESC LIMIT 1")
        .fetch_one(&w.app.pool)
        .await
        .unwrap();
    assert_eq!(finished["kind"], "staff");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_that_somebody_else_matched_are_not_decided(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, ivy) = (key(&w).await, browser(&w, &w.staff().await));
    let text = "Member ID,First Name,Last Name,Date of Birth\n1,Dee,Reed,1990-01-01\n";
    let made = ivy.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "members.csv", "size": text.len() }] }))).await;
    let id = made.body["id"].as_str().unwrap().to_string();
    w.app.files.put(&format!("imports/{id}/0"), text.into()).await.unwrap();
    assert_eq!(ivy.send("POST", &format!("/v1/imports/{id}/check"), None).await.status, 202);
    w.app.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    let path = format!("/v1/imports/{id}/mapping");
    let mut recipe = ivy.get(&path).await.body["recipe"].clone();
    recipe["defaults"] = json!({ "club": "Tidewater", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" });
    recipe["source"] = json!("tidewater-old");
    let saved = key.send("PUT", &path, Some(recipe)).await;
    assert_eq!(saved.status, 202, "{}", saved.body);
    w.app.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    let r = ivy.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({}))).await;
    assert_eq!((r.status.as_u16(), r.body.get("decided_by")), (202, Some(&Value::Null)), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_that_changed_after_the_check_are_not_loaded(pool: PgPool) {
    let w = World::new(pool).await;
    let ivy = browser(&w, &w.staff().await);
    let id = check(&w, &ivy, &[("people", PEOPLE)]).await;
    let other = imports::zip_up(&folder(&[("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))])).unwrap();
    w.app.files.put(&format!("imports/{id}/0"), other).await.unwrap();
    assert_eq!(ivy.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({}))).await.status, 202);
    w.app.run(Job::Load(id.parse().unwrap()), None).await.unwrap();
    let after = ivy.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!((after["state"].as_str(), rights(&w).await), (Some("failed"), vec![]), "{after}");
    assert!(after["failure"].as_str().unwrap().contains("is not the file that was checked"), "{after}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_puts_a_file_into_the_import_of_somebody_else(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, ivy) = (key(&w).await, browser(&w, &w.staff().await));
    let made = ivy.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "all.zip", "size": 2 }] }))).await.body;
    let path = format!("/v1/imports/{}/files/0", made["id"].as_str().unwrap());
    assert_eq!(key.send("PUT", &path, Some(json!({}))).await.status, 404);
    assert_eq!(ivy.send("PUT", &path, Some(json!({}))).await.status, 204);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_command_line_lets_rights_wait_too(pool: PgPool) {
    use sqlx::ConnectOptions;
    let w = World::new(pool).await;
    let harbor::files::Files::Folder(files) = &w.app.files else { panic!() };
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in folder(&[("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]) {
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    let address = w.app.pool.connect_options().to_url_lossy().to_string();
    let run = |more: &[&str]| {
        let done = std::process::Command::new(env!("CARGO_BIN_EXE_harbor"))
            .args(["import", "run"])
            .arg(dir.path())
            .args(["--files", files.to_str().unwrap()])
            .args(more)
            .env("DATABASE_URL", &address)
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8(done.stdout).unwrap()
    };
    let told = run(&[]);
    assert_eq!(rights(&w).await, Vec::<String>::new());
    assert!(told.contains("Waiting for a person to allow it, on the page of this import under Move data: 1"), "{told}");
    w.run("TRUNCATE people.relationship, platform.import_ask").await;
    w.run("DELETE FROM platform.import_record WHERE file = 'relationships'").await;
    let told = run(&["--allow-rights"]);
    assert_eq!((rights(&w).await, told.contains("Waiting")), (vec!["view".to_string()], false), "{told}");
}

// ------------------------------------------------------------------- adults and children

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn that_somebody_is_an_adult_is_asked_whatever_the_date_is(pool: PgPool) {
    let w = World::new(pool).await;
    let key = key(&w).await;
    let people = |ben: &str| format!("id,first_name,last_name,birth_date,adult_said\nP1,Ada,Moss,1980-02-03,\nP2,Ben,Moss,{ben}\n");
    for (ben, says) in [
        ("2016-05-06,true", "Ben Moss is an adult in the files."),
        ("2001-05-06,true", "Ben Moss was born on 2001-05-06, not on 2016-05-06, and is an adult in the files, so they would be an adult."),
        (",true", "Ben Moss has no birth date in the files, and 2016-05-06 in Harbor, and is an adult in the files, so they would be an adult."),
    ] {
        let (id, _) = bring(&w, &key, &[("people", &people(ben))]).await;
        let asks = waiting(&key, &id).await;
        assert_eq!(asks.iter().map(|a| a.1.as_str()).collect::<Vec<_>>(), vec![says], "{ben}");
    }
    let kept = "SELECT count(*) FROM people.person WHERE first_name = 'Ben' AND adult_said IS NULL AND birth_date = '2016-05-06'";
    assert_eq!(w.count(kept).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_waiting_row_says_which_record_it_is_about(pool: PgPool) {
    let w = World::new(pool).await;
    let key = key(&w).await;
    let people = PEOPLE.to_string() + "P3,Ada,Moss,\n";
    let (id, _) = bring(&w, &key, &[("people", &people), ("relationships", &format!("{TIE}R1,P3,P2,guardian,view,,\n"))]).await;
    let (ben, new): (Uuid, Uuid) = (
        person(&w, "Ben").await,
        sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ada' AND birth_date IS NULL").fetch_one(&w.app.pool).await.unwrap(),
    );
    let mut list = key.get(&format!("/v1/imports/{id}/waiting")).await.body;
    let ask = list[0].as_object_mut().unwrap();
    ask.remove("id");
    let wanted = json!({
        "person": { "id": ben, "name": "Ben Moss", "birth_date": "2016-05-06", "is_new": false },
        "holder": { "id": new, "name": "Ada Moss", "birth_date": null, "is_new": true },
        "says": "Ada Moss can see the details of Ben Moss.",
    });
    assert_eq!(Value::Object(ask.clone()), wanted, "another Ada Moss than the one the club knows");
}

/// Cal is an adult for no more than that nothing says child, and has an email.
const CAL: &str = "id,first_name,last_name,birth_date,category,adult_said\nP1,Ada,Moss,1980-02-03,,\nP2,Ben,Moss,2016-05-06,,\nP3,Cal,Moss,,";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_who_can_sign_in_becomes_a_child_by_a_file_that_a_key_brings(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let mail = MAIL.to_string() + "E3,P3,email,cal@example.com,true\n";
    let homes = "id,name,primary_person_id\nH1,Moss,P1\n";
    let place = "id,household_id,person_id,role\nM1,H1,P1,primary\nM2,H1,P3,child\n";
    let tie = format!("{TIE}R1,P1,P3,guardian,,,\n");
    let was = format!("{CAL},\n");
    bring(&w, &key, &[("people", &was), ("contacts", &mail)]).await;
    let cal = person(&w, "Cal").await;
    for (what, row, more) in [
        ("category", "Junior,".to_string(), vec![]),
        ("said", ",false".into(), vec![]),
        ("place", ",".into(), vec![("households", homes), ("household_members", place)]),
        ("tie", ",".into(), vec![("relationships", tie.as_str())]),
    ] {
        let me = w.sign_in("cal@example.com", None).await;
        let people = format!("{CAL}{row}\n");
        let mut files = vec![("people", people.as_str()), ("contacts", mail.as_str())];
        files.extend(more);
        let (id, _) = bring(&w, &key, &files).await;
        assert_eq!((w.count(GROWN).await, w.me("Bearer", &me, None).await.status), (1, 200), "{what}");
        let asks: Vec<_> = waiting(&key, &id).await.into_iter().filter(|a| a.1.starts_with("Cal Moss")).collect();
        assert_eq!(
            asks.iter().map(|a| a.1.as_str()).collect::<Vec<_>>(),
            vec!["Cal Moss is a child in the files, so they could not sign in any more."],
            "{what}"
        );
        let r = settle(&staff, &id, &asks, true).await;
        assert_eq!((r.body["settled"].as_i64(), w.count(GROWN).await), (Some(1), 0), "{what}: {}", r.body);
        w.run("UPDATE people.person SET adult_said = NULL, category = NULL WHERE first_name = 'Cal'").await;
        w.run("TRUNCATE people.household_member, people.household, people.relationship, platform.import_ask").await;
        w.run("DELETE FROM platform.import_record WHERE source_key IN ('H1', 'M1', 'M2', 'R1')").await;
        assert_eq!(w.count(GROWN).await, 1, "{what}");
        bring(&w, &key, &[("people", &was), ("contacts", &mail)]).await;
    }

    // And not by a key that changes the record itself.
    let version = async || sqlx::query_scalar::<_, i32>("SELECT version FROM people.person WHERE id = $1").bind(cal).fetch_one(&w.app.pool).await.unwrap();
    let send = async |method: &str, path: &str, version: i64, body: Value| {
        let me = Client { app: w.app.clone(), headers: key.headers.clone() }.with("if-match", &format!("\"{version}\""));
        me.send(method, path, Some(body)).await.status.as_u16()
    };
    let path = format!("/v1/people/{cal}");
    for body in [json!({ "category": "Junior" }), json!({ "birth_date": "2016-01-01" })] {
        assert_eq!(send("PATCH", &path, version().await.into(), body.clone()).await, 403, "{body}");
    }
    assert_eq!(send("PUT", &format!("{path}/adult"), 1, json!({ "adult": false, "how": "x" })).await, 403);
    let home = staff.post("/v1/households", json!({ "name": "Moss", "person_id": person(&w, "Ada").await })).await.body;
    let people = format!("/v1/households/{}/people", home["id"].as_str().unwrap());
    let at = home["version"].as_i64().unwrap();
    assert_eq!(send("POST", &people, at, json!({ "person_id": cal, "role": "child" })).await, 403);
    assert_eq!(send("POST", &people, at, json!({ "person_id": cal, "role": "other" })).await, 201);
    let (place, at): (Uuid, i32) =
        sqlx::query_as("SELECT id, version FROM people.household_member WHERE person_id = $1").bind(cal).fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(send("PATCH", &format!("/v1/household-people/{place}"), at.into(), json!({ "role": "child" })).await, 403);
    assert_eq!(w.count(GROWN).await, 1);
    let r = staff.send("PATCH", &path, Some(version().await.into()), Some(json!({ "category": "Junior" }))).await;
    assert_eq!((r.status.as_u16(), w.count(GROWN).await), (200, 0), "a person may: {}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_changes_at_once_make_no_adult_together(pool: PgPool) {
    let w = World::new(pool).await;
    let key = key(&w).await;
    let people = format!("{CAL}Junior,\n");
    let homes = "id,name,primary_person_id\nH1,Moss,P1\n";
    let places = |role: &str| format!("id,household_id,person_id,role\nM1,H1,P1,primary\nM2,H1,P3,{role}\n");
    bring(&w, &key, &[("people", &people), ("households", homes), ("household_members", &places("child"))]).await;
    let id = check(&w, &key, &[("people", &people), ("households", homes), ("household_members", &places("other"))]).await;
    // Another connection takes the category away. The place in the household says child still, so it asks nobody.
    let mut other = w.app.pool.begin().await.unwrap();
    sqlx::query("UPDATE people.person SET category = 'Adult' WHERE first_name = 'Cal'").execute(&mut *other).await.unwrap();
    let ends = async {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        other.commit().await.unwrap();
    };
    tokio::join!(load(&w, &key, &id, false), ends);
    assert_eq!(w.count(GROWN).await, 0);
    let asks = waiting(&key, &id).await;
    assert_eq!(asks.iter().map(|a| a.1.as_str()).collect::<Vec<_>>(), vec!["Cal Moss is an adult in the files, so they would be an adult."]);
}
