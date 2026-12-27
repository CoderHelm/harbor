//! Rights over somebody and birth dates that come in files wait for a person, unless a person who may decide brings them.
#![allow(clippy::unwrap_used)]

mod common;

use common::members::{World, text};
use common::{A_NEW_KEY, Browser, Client, Reply, folder, with_key};
use harbor::app::Job;
use harbor::imports;
use harbor_core::check::Folder;
use harbor_core::format::manifest;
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
    check_folder(w, me, &folder(files)).await
}

async fn check_folder(w: &World, me: &Client, files: &Folder) -> String {
    let zip = imports::zip_up(files).unwrap();
    let made = me.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "all.zip", "size": zip.len() }] }))).await;
    let id = made.body["id"].as_str().unwrap().to_string();
    w.app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
    assert_eq!(me.send("POST", &format!("/v1/imports/{id}/check"), None).await.status, 202);
    crate::common::program(&w.app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    id
}

async fn load(w: &World, me: &Client, id: &str, overwrite: bool) -> Value {
    let asked = me.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({ "overwrite": overwrite }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    crate::common::program(&w.app).await.run(Job::Load(id.parse().unwrap()), None).await.unwrap();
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

/// Works on what somebody began to confirm, as the program does by itself.
async fn go_on(w: &World) -> harbor::error::Result<()> {
    let program = crate::common::program(&w.app).await;
    for id in sqlx::query_scalar("SELECT id FROM people.right_run WHERE state = 'running'").fetch_all(&w.app.pool).await.unwrap() {
        harbor::unconfirmed::run(&program, id, None).await?;
    }
    Ok(())
}

/// What is kept of those who wait is what it is made of.
async fn kept_right(w: &World) {
    let off = "SELECT (SELECT count(*) FROM (TABLE people.open_right EXCEPT TABLE people.to_open_right) x) + (SELECT count(*) FROM (TABLE people.to_open_right EXCEPT TABLE people.open_right) x)
      + (SELECT count(*) FROM (TABLE people.open_person EXCEPT TABLE people.to_open_person) x) + (SELECT count(*) FROM (TABLE people.to_open_person EXCEPT TABLE people.open_person) x) + (SELECT count(*) FROM people.list_later)";
    assert_eq!(w.count(off).await, 0);
}

/// Who did it, what it says and whom it is about, of one kind of entry in the log.
async fn log(w: &World, action: &str) -> Vec<(String, Value, Value)> {
    let sql = "SELECT p.first_name || ' ' || coalesce(l.actor ->> 'kind', ''), coalesce(l.before, 'null'), l.after FROM platform.audit_log l JOIN people.person p ON p.id = l.person_id WHERE l.action = $1 ORDER BY p.first_name, l.id";
    sqlx::query_as(sql).bind(action).fetch_all(&w.app.pool).await.unwrap()
}

/// Those whose emails or rights nobody at the club has decided about.
async fn to_confirm(who: &Browser, ask: &str) -> Value {
    let r = who.get(&format!("/v1/emails-to-confirm/page{ask}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body["rows"].clone()
}

async fn waiting(me: &Client, id: &str) -> Vec<(Uuid, String)> {
    let list = me.get(&format!("/v1/imports/{id}/waiting")).await.body;
    let list = list.as_array().cloned().unwrap_or_default();
    list.iter().map(|a| (a["id"].as_str().unwrap().parse().unwrap(), a["says"].as_str().unwrap().into())).collect()
}

async fn settle(who: &Browser, id: &str, asks: &[(Uuid, String)], allow: bool) -> Reply {
    let path = format!("/v1/imports/{id}/waiting");
    let list = who.get(&path).await.body;
    let holders = list.as_array().into_iter().flatten().map(|a| &a["holder"]).filter(|h| h.is_object());
    let seen = |h: &Value| h["emails"].as_array().unwrap().iter().map(|e| e["email"].clone()).collect::<Vec<_>>();
    let emails: Vec<Value> = holders.map(|h| json!({ "person_id": h["id"], "emails": seen(h) })).collect();
    who.post(&path, json!({ "ids": asks.iter().map(|a| a.0).collect::<Vec<_>>(), "allow": allow, "emails": emails })).await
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
        w.run("TRUNCATE documents.right_proof, people.household_member, people.household, people.relationship").await;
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
        w.run("TRUNCATE documents.right_proof, people.relationship, platform.import_ask").await;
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
    crate::common::program(&w.app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    let path = format!("/v1/imports/{id}/mapping");
    let mut recipe = ivy.get(&path).await.body["recipe"].clone();
    recipe["defaults"] = json!({ "club": "Tidewater", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" });
    recipe["source"] = json!("tidewater-old");
    let saved = key.send("PUT", &path, Some(recipe)).await;
    assert_eq!(saved.status, 202, "{}", saved.body);
    crate::common::program(&w.app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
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
    crate::common::program(&w.app).await.run(Job::Load(id.parse().unwrap()), None).await.unwrap();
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
    w.run("TRUNCATE documents.right_proof, people.relationship, platform.import_ask").await;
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
        "person": { "id": ben, "name": "Ben Moss", "birth_date": "2016-05-06", "is_new": false, "emails": [{ "email": "ada@example.com", "decided": true }] },
        "holder": { "id": new, "name": "Ada Moss", "birth_date": null, "is_new": true, "emails": [] },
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
        w.run("TRUNCATE documents.right_proof, people.household_member, people.household, people.relationship, platform.import_ask").await;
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

// ------------------------------------------------------------ whose an email is

const CALS: &str = "E3,P3,email,cal@example.com,true\n";
const UNSURE: &str = "Cal Moss can see the details of Ben Moss. Nobody has decided yet that cal@example.com is theirs, and allowing this does.";

/// The first names of the children that whoever signs in with this email may see.
async fn sees(w: &World, email: &str) -> Vec<String> {
    let me = w.sign_in(email, None).await;
    let member = Client::new(&w.app).with("authorization", &format!("Bearer {}", text(&me, "access_token")));
    let all = member.get("/v1/me/household").await.body;
    all.as_array().unwrap().iter().map(|c| c["first_name"].as_str().unwrap().to_string()).collect()
}

/// Rights of Cal over Ben, given at the desk.
async fn give(w: &World, staff: &Browser, more: Value) -> Reply {
    let (cal, ben) = (person(w, "Cal").await, person(w, "Ben").await);
    let mut tie = json!({ "from_person_id": cal, "to_person_id": ben, "kind": "guardian", "rights": ["view"] });
    tie.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    staff.post("/v1/relationships", tie).await
}

/// Cal, with an email that a key brought and that nobody has decided about.
async fn brought(w: &World) -> Client {
    let key = key(w).await;
    bring(w, &key, &[("people", THREE), ("contacts", &(MAIL.to_string() + CALS))]).await;
    assert_eq!(emails(w, "Cal").await, vec!["cal@example.com"]);
    key
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_that_come_with_an_email_ask_about_both(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let tie = format!("{TIE}R1,P3,P2,guardian,view,,\n");
    let (id, _) = bring(&w, &key, &[("people", THREE), ("contacts", &(MAIL.to_string() + CALS)), ("relationships", &tie)]).await;
    let asks = waiting(&key, &id).await;
    assert_eq!((asks.len(), asks[0].1.as_str(), rights(&w).await.len()), (1, UNSURE, 0));
    let list = key.get(&format!("/v1/imports/{id}/waiting")).await.body;
    assert_eq!(list[0]["holder"]["emails"], json!([{ "email": "cal@example.com", "decided": false }]));
    assert_eq!(list[0]["person"]["emails"], json!([{ "email": "ada@example.com", "decided": true }]));
    assert_eq!(sees(&w, "cal@example.com").await, Vec::<String>::new());

    let r = settle(&staff, &id, &asks, true).await;
    assert_eq!(r.body["settled"], 1, "{}", r.body);
    assert_eq!(sees(&w, "cal@example.com").await, vec!["Ben"]);
    let after = json!({ "title": "Email confirmed", "says": "cal@example.com is theirs.", "reason": "Confirmed with rights from an import", "email": "cal@example.com" });
    assert_eq!(log(&w, "person.email_decided").await, vec![("Cal staff".to_string(), Value::Null, after)]);
    // A key that sends it once more takes nothing back.
    bring(&w, &key, &[("contacts", &(MAIL.to_string() + "E3,P3,email,CAL@example.com,false\nE4,P3,email,cal@example.com,false\n"))]).await;
    assert_eq!(sees(&w, "cal@example.com").await, vec!["Ben"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn ending_the_rights_first_hides_no_email(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let me = browser(&w, &staff);
    let tie = |ends: &str| format!("{TIE}R1,P3,P2,guardian,view,,{ends}\n");
    for by_file in [true, false] {
        let (id, _) = bring(&w, &key, &[("people", THREE), ("relationships", &tie(""))]).await;
        assert_eq!(settle(&staff, &id, &waiting(&key, &id).await, true).await.body["settled"], 1);
        if by_file {
            let id = check(&w, &key, &[("relationships", &tie("2000-01-01"))]).await;
            load(&w, &me, &id, true).await;
        } else {
            let (id, version): (Uuid, i32) = sqlx::query_as("SELECT id, version FROM people.relationship").fetch_one(&w.app.pool).await.unwrap();
            let one = Client { app: w.app.clone(), headers: key.headers.clone() }.with("if-match", &format!("\"{version}\""));
            assert_eq!(one.send("POST", &format!("/v1/relationships/{id}/end"), Some(json!({}))).await.status, 200);
        }
        let over = w.count("SELECT count(*) FROM people.relationship WHERE rights <> '{}' AND (ends_on IS NULL OR ends_on >= current_date)").await;
        assert_eq!(over, 0, "a key may end them: {by_file}");
        let files = MAIL.to_string() + CALS;
        let id = check(&w, &key, &[("people", THREE), ("contacts", &files), ("relationships", &tie("2099-01-01"))]).await;
        load(&w, &me, &id, true).await;
        let says = UNSURE.replacen("Ben Moss.", "Ben Moss, until 2099-01-01.", 1);
        assert_eq!(waiting(&key, &id).await.iter().map(|a| a.1.as_str()).collect::<Vec<_>>(), vec![says.as_str()], "{by_file}");
        assert_eq!(sees(&w, "cal@example.com").await, Vec::<String>::new());
        w.run("UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE value = 'cal@example.com'").await;
        w.run("TRUNCATE documents.right_proof, people.relationship, platform.import_ask").await;
        w.run("DELETE FROM platform.import_record WHERE source_key IN ('R1', 'E3')").await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_waits_never_goes_live_because_rights_end(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    bring(&w, &key, &[("people", THREE)]).await;
    let tie = give(&w, &staff, json!({})).await.body;
    let (id, _) = bring(&w, &key, &[("contacts", &(MAIL.to_string() + CALS))]).await;
    assert_eq!(waiting(&key, &id).await.len(), 1);
    let end = format!("/v1/relationships/{}/end", tie["id"].as_str().unwrap());
    assert_eq!(staff.send("POST", &end, tie["version"].as_i64(), Some(json!({}))).await.status, 200);
    let labelled = "id,person_id,kind,value,is_primary,label\nE3,P3,email,cal@example.com,true,home\n";
    let other_row = "id,person_id,kind,value,is_primary\nE7,P3,email,Cal@example.com,true\n";
    for files in [labelled, other_row] {
        bring(&w, &key, &[("contacts", files)]).await;
        assert_eq!(emails(&w, "Cal").await, Vec::<String>::new(), "{files}");
    }
    // Nor once it was left out.
    let open: Vec<(Uuid, Uuid)> = sqlx::query_as("SELECT id, batch_id FROM platform.import_ask WHERE settled_at IS NULL").fetch_all(&w.app.pool).await.unwrap();
    for (ask, batch) in open {
        assert_eq!(settle(&staff, &batch.to_string(), &[(ask, String::new())], false).await.body["settled"], 1);
    }
    bring(&w, &key, &[("contacts", &other_row.replace("true", "false"))]).await;
    assert_eq!(emails(&w, "Cal").await, Vec::<String>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_who_brings_rights_is_asked_about_an_email_they_did_not_bring(pool: PgPool) {
    let w = World::new(pool).await;
    // A key makes a record under the number that the other system gives somebody later.
    brought(&w).await;
    let ivy = browser(&w, &w.staff().await);
    let tie = format!("{TIE}R1,P3,P2,guardian,view,,\nR2,P1,P2,guardian,view,,\n");
    let (id, done) = bring(&w, &ivy, &[("people", THREE), ("relationships", &tie)]).await;
    assert_eq!((done["decided_by"].is_string(), done["waiting"].as_i64()), (true, Some(1)), "{done}");
    assert_eq!(waiting(&ivy, &id).await[0].1, UNSURE);
    assert_eq!((sees(&w, "cal@example.com").await, sees(&w, "ada@example.com").await), (vec![], vec!["Ben".to_string()]));
    // Their next files have the email as well, so they have decided about it, though nothing about it is new.
    let more = tie.replace("R1,P3,P2,guardian,view", "R3,P3,P2,caregiver,view");
    let (_, done) = bring(&w, &ivy, &[("contacts", &(MAIL.to_string() + CALS)), ("relationships", &more)]).await;
    assert_eq!((done["waiting"].as_i64(), sees(&w, "cal@example.com").await), (Some(0), vec!["Ben".to_string()]), "{done}");
    assert_eq!(log(&w, "person.email_decided").await.len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_given_at_the_desk_need_the_email_too(pool: PgPool) {
    let w = World::new(pool).await;
    brought(&w).await;
    let staff = w.staff().await;
    let cal = person(&w, "Cal").await;
    let r = give(&w, &staff, json!({})).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (409, Some("email_undecided")), "{}", r.body);
    assert!(r.body["detail"].as_str().unwrap().contains("cal@example.com"), "{}", r.body);
    assert_eq!(give(&w, &staff, json!({ "emails": ["other@example.com"] })).await.status, 409);
    let r = give(&w, &staff, json!({ "emails": ["Cal@example.com"] })).await;
    assert_eq!((r.status.as_u16(), sees(&w, "cal@example.com").await), (201, vec!["Ben".to_string()]), "{}", r.body);

    // A tie that is over is brought back like a new one.
    let end = format!("/v1/relationships/{}/end", r.body["id"].as_str().unwrap());
    let over = staff.send("POST", &end, r.body["version"].as_i64(), Some(json!({}))).await.body;
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'cal.too@example.com' FROM people.person WHERE first_name = 'Cal'").await;
    let path = format!("/v1/relationships/{}", over["id"].as_str().unwrap());
    let back = async |emails: &[&str]| {
        let body = json!({ "rights": ["view"], "ends_on": null, "emails": emails });
        staff.send("PATCH", &path, over["version"].as_i64(), Some(body)).await
    };
    assert_eq!(back(&[]).await.body["type"], "email_undecided");
    assert_eq!(back(&["cal.too@example.com"]).await.status, 200);
    let shown = staff.get(&format!("/v1/people/{cal}")).await.body;
    assert!(shown["contacts"].as_array().unwrap().iter().all(|c| c["decided"] == true), "{shown}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_nobody_decided_about_opens_no_rights_that_were_there_before(pool: PgPool) {
    let w = World::new(pool).await;
    let key = key(&w).await;
    let staff = w.staff().await;
    bring(&w, &key, &[("people", THREE)]).await;
    assert_eq!(give(&w, &staff, json!({})).await.status, 201);
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'cal@example.com' FROM people.person WHERE first_name = 'Cal'").await;
    assert_eq!(sees(&w, "cal@example.com").await, Vec::<String>::new());
    // Staff who look at the record say whose it is, with the email that is there already. A key does not.
    let cal = person(&w, "Cal").await;
    let path = format!("/v1/people/{cal}/email");
    let body = json!({ "email": "cal@example.com", "how": "Came to the desk with a passport" });
    let at = staff.get(&format!("/v1/people/{cal}")).await.body["version"].as_i64();
    let by_key = Client { app: w.app.clone(), headers: key.headers.clone() }.with("if-match", &format!("\"{}\"", at.unwrap()));
    assert_eq!(by_key.send("PUT", &path, Some(body.clone())).await.status, 403);
    assert_eq!(staff.send("PUT", &path, at, Some(body)).await.status, 200);
    assert_eq!(sees(&w, "cal@example.com").await, vec!["Ben"]);
    // Once it is gone, somebody else may have it. It comes back without the decision.
    w.run("UPDATE people.person_contact SET ended_at = now() WHERE value = 'cal@example.com'").await;
    w.run("UPDATE people.person_contact SET ended_at = NULL WHERE value = 'cal@example.com'").await;
    assert_eq!(sees(&w, "cal@example.com").await, Vec::<String>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_record_that_a_key_makes_has_an_email_nobody_decided_about(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let new = |first: &str| json!({ "first_name": first, "last_name": "Reed", "birth_date": "1985-01-01", "email": format!("{first}@example.com") });
    let (dee, eli) = (key.send("POST", "/v1/people", Some(new("Dee"))).await.body, staff.post("/v1/people", new("Eli")).await.body);
    let decided = async |who: &Value| {
        let shown = staff.get(&format!("/v1/people/{}", who["id"].as_str().unwrap())).await.body;
        shown["contacts"][0]["decided"].as_bool()
    };
    assert_eq!((decided(&dee).await, decided(&eli).await), (Some(false), Some(true)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_records_made_one_bring_no_email_to_rights_unseen(pool: PgPool) {
    let w = World::new(pool).await;
    brought(&w).await;
    let staff = w.staff().await;
    let (ada, ben, cal) = (person(&w, "Ada").await, person(&w, "Ben").await, person(&w, "Cal").await);
    let tie = json!({ "from_person_id": ada, "to_person_id": ben, "kind": "guardian", "rights": ["view"] });
    assert_eq!(staff.post("/v1/relationships", tie).await.status, 201);
    for (keep, gone) in [(ada, cal), (cal, ada)] {
        let both = staff.get(&format!("/v1/people/{keep}/merge/{gone}")).await.body;
        assert_eq!(both["undecided"], json!(["cal@example.com"]), "{both}");
    }
    let both = staff.get(&format!("/v1/people/{ada}/merge/{cal}")).await.body;
    let join = async |emails: &[&str]| {
        let body = json!({ "other_id": cal, "other_version": both["other"]["version"], "reason": "Same card", "emails": emails });
        staff.send("POST", &format!("/v1/people/{ada}/merge"), both["keep"]["version"].as_i64(), Some(body)).await
    };
    let r = join(&[]).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (409, Some("email_undecided")), "{}", r.body);
    assert_eq!(join(&["cal@example.com"]).await.status, 200);
    assert_eq!((sees(&w, "cal@example.com").await, sees(&w, "ada@example.com").await), (vec!["Ben".to_string()], vec!["Ben".to_string()]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_merge_without_rights_keeps_the_doubt_about_an_email(pool: PgPool) {
    let w = World::new(pool).await;
    brought(&w).await;
    let staff = w.staff().await;
    let (ada, ben, cal) = (person(&w, "Ada").await, person(&w, "Ben").await, person(&w, "Cal").await);
    let both = staff.get(&format!("/v1/people/{cal}/merge/{ada}")).await.body;
    let body = json!({ "other_id": ada, "other_version": both["other"]["version"], "reason": "Same card" });
    assert_eq!(staff.send("POST", &format!("/v1/people/{cal}/merge"), both["keep"]["version"].as_i64(), Some(body)).await.status, 200);
    let tie = json!({ "from_person_id": cal, "to_person_id": ben, "kind": "guardian", "rights": ["view"] });
    let r = staff.post("/v1/relationships", tie).await;
    assert_eq!(r.status, 409, "{}", r.body);
    let detail = r.body["detail"].as_str().unwrap();
    assert!(detail.contains("cal@example.com") && !detail.contains("ada@example.com"), "{detail}");
}

/// The migrations that bring member sign-in, in their order.
const OWN: [i64; 2] = [18, 92];
const STAFF: &str = r#"{"kind":"staff","name":"Ivy"}"#;
const KEY: &str = r#"{"kind":"key","name":"Bridge"}"#;

/// A database as it is before the update.
struct Before(PgPool);

impl Before {
    async fn new(pool: PgPool) -> Self {
        for m in harbor::db::MIGRATIONS.iter().filter(|m| !OWN.contains(&m.version)) {
            sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
        }
        Self(pool)
    }
    async fn run(&self, sql: String) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&self.0).await.unwrap();
    }
    /// Added one by one, with the line in the log that the same request writes.
    async fn added(&self, first: &str, born: &str, by: &str) -> Uuid {
        let id = Uuid::now_v7();
        self.run(format!(
            "BEGIN; INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ('{id}', '{first}', 'Moss', '{born}');
             INSERT INTO people.person_contact (id, person_id, kind, value) VALUES ('{id}', '{id}', 'email', '{first}@example.com');
             INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id) VALUES ('{id}', '{by}', 'person.created', 'person', '{id}', '{id}'); COMMIT"
        ))
        .await;
        id
    }
    /// What an import leaves behind for one row.
    async fn loaded(&self, file: &str, target: Uuid, by: &str, fingerprint: &str, version: i32) {
        let batch = Uuid::now_v7();
        self.run(format!(
            "INSERT INTO platform.import_batch (id, name, state, started_by, source) VALUES ('{batch}', 'x', 'done', '{by}', 'old');
             INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
               VALUES ('old', '{file}', '{target}', '{fingerprint}', '{target}', {version}, '{batch}')"
        ))
        .await;
    }
    async fn brought_by_files(&self, first: &str, by: &str, fingerprint: &str, version: i32) -> Uuid {
        let id = Uuid::now_v7();
        self.run(format!(
            "INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ('{id}', '{first}', 'Moss', '1980-02-03');
             INSERT INTO people.person_contact (id, person_id, kind, value, version) VALUES ('{id}', '{id}', 'email', '{first}@example.com', {version})"
        ))
        .await;
        self.loaded("contacts", id, by, fingerprint, version).await;
        id
    }
    async fn tie(&self, from: Uuid, to: Uuid, by: Option<&str>) -> Uuid {
        let id = Uuid::now_v7();
        let line = by.map_or(String::new(), |by| {
            format!(
                "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id)
                   SELECT gen_random_uuid(), '{by}', 'relationship.added', 'relationship', '{id}', p FROM unnest('{{{from},{to}}}'::uuid[]) p;"
            )
        });
        self.run(format!("BEGIN; INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES ('{id}', '{from}', '{to}', 'guardian', '{{view}}'); {line} COMMIT")).await;
        id
    }
    async fn update(self) -> PgPool {
        for m in harbor::db::MIGRATIONS.iter().filter(|m| OWN.contains(&m.version)) {
            sqlx::raw_sql(m.sql.clone()).execute(&self.0).await.unwrap();
        }
        self.0
    }
}

/// The emails a person decided about.
async fn decided(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT email FROM people.email_decision ORDER BY email").fetch_all(pool).await.unwrap()
}

const PRINT: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

#[sqlx::test(migrations = false)]
async fn an_update_decides_only_emails_that_somebody_at_the_desk_wrote(pool: PgPool) {
    let b = Before::new(pool).await;
    b.added("at-the-desk", "1980-02-03", STAFF).await;
    b.added("by-a-key", "1980-02-03", KEY).await;
    let changed = b.added("changed-since", "1980-02-03", STAFF).await;
    b.run(format!("UPDATE people.person_contact SET value = 'other@example.com', version = 2 WHERE id = '{changed}'")).await;
    let (kept, gone) = (b.added("kept", "1980-02-03", STAFF).await, b.added("gone", "1980-02-03", STAFF).await);
    b.run(format!("DELETE FROM people.person_contact WHERE id = '{gone}'")).await;
    b.run(format!("INSERT INTO people.person_merge (id, kept_id, gone_id, before, choices, moved, reason, made_by) VALUES ('{gone}', '{kept}', '{gone}', '{{}}', '{{}}', '{{}}', 'x', '{KEY}')")).await;
    b.brought_by_files("sent-by-staff", STAFF, PRINT, 1).await;
    let pool = b.update().await;
    assert_eq!(decided(&pool).await, vec!["at-the-desk@example.com"]);
    let by: Value = sqlx::query_scalar("SELECT decided_by FROM people.email_decision").fetch_one(&pool).await.unwrap();
    assert_eq!(by["name"], "Ivy");
}

/// A turn that goes back writes the version of today into what an earlier import left behind.
#[sqlx::test(migrations = false)]
async fn an_update_does_not_decide_an_email_that_changed_before_a_turn_went_back(pool: PgPool) {
    let b = Before::new(pool).await;
    b.brought_by_files("changed", STAFF, PRINT, 2).await;
    assert_eq!(decided(&b.update().await).await, Vec::<String>::new());
}

/// Giving a record its number in the other system points at an import that never held it.
#[sqlx::test(migrations = false)]
async fn an_update_does_not_decide_an_email_that_only_got_a_number(pool: PgPool) {
    let b = Before::new(pool).await;
    let mal = b.added("mal", "1980-02-03", KEY).await;
    b.loaded("contacts", mal, STAFF, "", 1).await;
    assert_eq!(decided(&b.update().await).await, Vec::<String>::new());
}

#[sqlx::test(migrations = false)]
async fn rights_that_nobody_at_the_club_gave_open_nothing_after_an_update(pool: PgPool) {
    let b = Before::new(pool).await;
    let mut parents = Vec::new();
    for (first, by, file) in [("mal", None, Some(KEY)), ("nia", Some(KEY), None), ("oda", Some(STAFF), None), ("pam", None, Some(STAFF))] {
        let (from, to) = (b.added(first, "1980-02-03", STAFF).await, b.added(&format!("child-of-{first}"), "2016-05-06", STAFF).await);
        let tie = b.tie(from, to, by).await;
        if let Some(by) = file {
            b.loaded("relationships", tie, by, PRINT, 1).await;
        }
        parents.push(first);
    }
    let w = World::new(b.update().await).await;
    let mut seen = Vec::new();
    for first in parents {
        seen.extend(sees(&w, &format!("{first}@example.com")).await);
    }
    assert_eq!(seen, vec!["child-of-oda"]);
    let staff = w.staff().await;
    let list = to_confirm(&staff, "").await;
    let row = |r: &Value| {
        (r["name"].as_str().unwrap().to_string(), r["rights"][0]["name"].as_str().unwrap_or_default().to_string(), r["from_a_program"].as_bool().unwrap())
    };
    let rows: Vec<_> = list.as_array().unwrap().iter().filter(|r| !r["rights"].as_array().unwrap().is_empty()).map(row).collect();
    let is = |who: &str, first: bool| (format!("{who} Moss"), format!("child-of-{who} Moss"), first);
    assert_eq!(rows, vec![is("mal", true), is("nia", true), is("pam", false)], "{list}");
}

/// Who runs the members of the only club, which is the club of everybody here from now on.
async fn members_run(w: &World, runner: &str) {
    let sql = format!(
        "UPDATE people.person SET home_club_id = (SELECT id FROM platform.club); INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), id, 'people', '{runner}' FROM platform.club"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&w.app.pool).await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn an_update_goes_through_whoever_runs_the_members_of_a_club(pool: PgPool) {
    let b = Before::new(pool).await;
    let mut given = Vec::new();
    for runner in ["there", "here"] {
        let club = Uuid::now_v7();
        b.run(format!(
            "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('{club}', 'Saltmarsh {runner}', 'America/New_York', 'USD', 'US')"
        ))
        .await;
        for (first, by) in [("oda", Some(STAFF)), ("nia", Some(KEY)), ("mal", None)] {
            let name = format!("{first}-{runner}");
            let (from, to) = (b.added(&name, "1980-02-03", STAFF).await, b.added(&format!("child-of-{name}"), "2016-05-06", STAFF).await);
            b.run(format!("UPDATE people.person SET home_club_id = '{club}' WHERE id IN ('{from}', '{to}')")).await;
            let tie = b.tie(from, to, by).await;
            if first == "oda" {
                given.push(tie);
            }
        }
        b.run(format!("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{club}', 'people', '{runner}')")).await;
    }
    let pool = b.update().await;
    let sure: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM people.relationship WHERE confirmed ORDER BY id").fetch_all(&pool).await.unwrap();
    assert_eq!(sure, given);
    // What a tie says is still guarded.
    let r = sqlx::raw_sql("UPDATE people.relationship SET rights = '{view,book_for}'").execute(&pool).await;
    assert!(r.unwrap_err().to_string().contains("the current system still runs"));
}

/// Rights that are written without a word about who gave them, as a program from before this does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_open_nothing_until_it_is_said_that_somebody_confirmed_them(pool: PgPool) {
    let w = World::new(pool).await;
    w.run(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights)
         SELECT gen_random_uuid(), p.id, b.id, 'guardian', '{sign_for,view}' FROM people.person p, people.person b WHERE p.first_name = 'Ada' AND b.first_name = 'Ben'",
    )
    .await;
    assert_eq!(sees(&w, "ada@example.com").await, Vec::<String>::new());
    let staff = w.staff().await;
    let (ada, ben) = (person(&w, "Ada").await, person(&w, "Ben").await);
    let warned = |p: &Value| p["flags"].as_array().unwrap().iter().any(|f| f["code"] == "no_guardian");
    for (who, holds) in [(ada, true), (ben, false)] {
        let page = staff.get(&format!("/v1/people/{who}")).await.body;
        let tie = &page["relationships"][0];
        assert_eq!((&tie["unconfirmed"], &tie["holds"], warned(&page)), (&json!(true), &json!(holds), !holds), "{page}");
    }
    w.run("UPDATE people.relationship SET confirmed = true").await;
    let page = staff.get(&format!("/v1/people/{ben}")).await.body;
    assert_eq!((&page["relationships"][0]["unconfirmed"], warned(&page)), (&json!(false), false), "{page}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_are_confirmed_at_a_club_that_another_system_runs(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    bring(&w, &browser(&w, &staff), &[("people", PEOPLE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    unconfirmed(&w).await;
    members_run(&w, "there").await;
    let right = to_confirm(&staff, "").await[0]["rights"][0].clone();
    let one =
        json!({ "people": [{ "person_id": person(&w, "Ada").await, "rights": [{ "id": right["id"], "version": right["version"] }] }], "how": "Signed form" });
    let r = staff.post("/v1/emails-to-confirm", one).await;
    assert_eq!((r.status.as_u16(), r.body["confirmed"].as_i64(), sees(&w, "ada@example.com").await), (200, Some(1), vec!["Ben".to_string()]), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_same_files_again_confirm_rights_at_a_club_that_harbor_runs(pool: PgPool) {
    let w = World::new(pool).await;
    let me = browser(&w, &w.staff().await);
    let tie = format!("{TIE}R1,P1,P2,guardian,view,,\n");
    bring(&w, &me, &[("relationships", &tie)]).await;
    unconfirmed(&w).await;
    members_run(&w, "here").await;
    bring(&w, &me, &[("relationships", &tie)]).await;
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
}

/// They repeat what stands here, also what a key wrote, and do not say who decided about it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_of_harbor_itself_decide_nothing_that_stands_already(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    bring(&w, &me, &[("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    unconfirmed(&w).await;
    w.run("DELETE FROM people.email_decision").await;
    let (ada, ben) = (person(&w, "Ada").await, person(&w, "Ben").await);
    let tie: Uuid = sqlx::query_scalar("SELECT id FROM people.relationship").fetch_one(&w.app.pool).await.unwrap();
    let mail: Uuid =
        sqlx::query_scalar("SELECT id FROM people.person_contact WHERE person_id = $1 AND kind = 'email'").bind(ada).fetch_one(&w.app.pool).await.unwrap();
    let files = Folder::from([
        ("harbor.json".to_string(), manifest("harbor").into_bytes()),
        ("contacts.csv".into(), format!("id,person_id,kind,value,is_primary\n{mail},{ada},email,ada@example.com,true\n").into_bytes()),
        ("relationships.csv".into(), format!("{TIE}{tie},{ada},{ben},guardian,view,,\n").into_bytes()),
    ]);
    let id = check_folder(&w, &me, &files).await;
    load(&w, &me, &id, true).await;
    assert_eq!(decided(&w.app.pool).await, Vec::<String>::new());
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE NOT confirmed").await, 1);
    // Files of another system with the same in them do.
    bring(&w, &me, &[("contacts", MAIL), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
}

/// The rights from here and the last day from the files are more than either of them says.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_row_made_of_two_waits_when_nobody_said_all_of_it(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let says = |from: &str| format!("{TIE}R1,P1,P2,guardian,view,{from},2040-12-31\n");
    bring(&w, &me, &[("relationships", &says(""))]).await;
    w.run("UPDATE people.relationship SET rights = '{book_for,view}', ends_on = '2040-06-30', version = version + 1").await;
    w.run("UPDATE people.relationship SET confirmed = true").await;
    kept_beside(&w, "relationships", "R1", json!({ "rights": ["view"] }), json!({ "rights": ["book_for", "view"] })).await;
    let (id, done) = bring(&w, &me, &[("relationships", &says("2020-01-01"))]).await;
    let stands: (Vec<String>, String) = sqlx::query_as("SELECT rights, ends_on::text FROM people.relationship").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!((stands.0.len(), stands.1.as_str(), done["waiting"].as_i64()), (2, "2040-06-30", Some(1)), "{done}");
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
    assert_eq!(settle(&staff, &id, &waiting(&me, &id).await, true).await.body["settled"], 1);
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE ends_on = '2040-12-31' AND confirmed").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_nobody_is_known_to_have_decided_about_opens_nothing_until_then(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let tie = format!("{TIE}R1,P1,P2,guardian,view,,\n");
    let (id, _) = bring(&w, &key, &[("people", THREE), ("relationships", &tie)]).await;
    assert_eq!(settle(&staff, &id, &waiting(&key, &id).await, true).await.body["settled"], 1);
    // As an update leaves them: the right is there, and nobody knows whose the email is.
    w.run("DELETE FROM people.email_decision").await;
    assert_eq!(sees(&w, "ada@example.com").await, Vec::<String>::new());
    let (_, done) = bring(&w, &key, &[("people", THREE), ("contacts", MAIL), ("relationships", &tie)]).await;
    assert_eq!((done["waiting"].as_i64(), sees(&w, "ada@example.com").await), (Some(0), vec![]), "{done}");
    // Files that a person brings settle all that are in them.
    bring(&w, &browser(&w, &staff), &[("contacts", MAIL)]).await;
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
}

/// Rights over Ben that were there before an update and that nobody at the club gave.
async fn unconfirmed(w: &World) {
    w.run("UPDATE people.relationship SET confirmed = false").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_confirm_rights_as_they_were_on_the_screen(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let tie = format!("{TIE}R1,P1,P2,guardian,view,,\n");
    bring(&w, &browser(&w, &staff), &[("people", THREE), ("relationships", &tie)]).await;
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
    unconfirmed(&w).await;
    assert_eq!(sees(&w, "ada@example.com").await, Vec::<String>::new());
    let (ada, ben) = (person(&w, "Ada").await, person(&w, "Ben").await);
    let family = staff.get(&format!("/v1/people/{ben}/family")).await.body;
    assert_eq!(family["ties"][0]["unconfirmed"], true, "{family}");
    // The same rights from a key once more say nothing new.
    bring(&w, &key, &[("relationships", &tie)]).await;
    assert_eq!(sees(&w, "ada@example.com").await, Vec::<String>::new());

    let list = to_confirm(&staff, "").await;
    let right = &list[0]["rights"][0];
    assert_eq!(
        (list.as_array().unwrap().len(), &list[0]["emails"], &right["name"], &right["rights"]),
        (1, &json!([]), &json!("Ben Moss"), &json!(["view"])),
        "{list}"
    );
    let one = |version: i64| json!({ "people": [{ "person_id": ada, "rights": [{ "id": right["id"], "version": version }] }], "how": "Signed form" });
    let version = right["version"].as_i64().unwrap();
    let r = staff.post("/v1/emails-to-confirm", one(version + 1)).await;
    assert_eq!((r.body["confirmed"].as_i64(), sees(&w, "ada@example.com").await), (Some(0), vec![]), "{}", r.body);
    let r = staff.post("/v1/emails-to-confirm", one(version)).await;
    assert_eq!((r.body["confirmed"].as_i64(), sees(&w, "ada@example.com").await), (Some(1), vec!["Ben".to_string()]), "{}", r.body);
    assert_eq!(to_confirm(&staff, "").await, json!([]));
    let told = log(&w, "relationship.confirmed").await;
    assert_eq!(told.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), vec!["Ada staff", "Ben staff"], "{told:?}");
    assert_eq!((&told[0].2["says"], &told[0].2["reason"]), (&json!("Ada Moss can see the details of Ben Moss."), &json!("Signed form")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_of_staff_confirm_the_rights_in_them_and_no_others(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let tie = format!("{TIE}R1,P1,P2,guardian,view,,\n");
    let files = [("people", THREE), ("relationships", tie.as_str())];
    bring(&w, &me, &files).await;
    unconfirmed(&w).await;
    // More than the files say, so they do not speak for it.
    w.run("UPDATE people.relationship SET rights = '{view,book_for}'").await;
    bring(&w, &me, &files).await;
    assert_eq!(sees(&w, "ada@example.com").await, Vec::<String>::new());
    // Somebody else's by now.
    w.run("UPDATE people.relationship SET rights = '{view}', from_person_id = (SELECT id FROM people.person WHERE first_name = 'Cal')").await;
    bring(&w, &me, &files).await;
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE NOT confirmed").await, 1);
    w.run("UPDATE people.relationship SET from_person_id = (SELECT id FROM people.person WHERE first_name = 'Ada')").await;
    bring(&w, &me, &files).await;
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_rights_of_one_import_are_confirmed_together(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let tie = format!("{TIE}R1,P1,P2,guardian,view,,\nR2,P3,P2,guardian,view,,\n");
    let (id, _) = bring(&w, &browser(&w, &staff), &[("people", THREE), ("contacts", &(MAIL.to_string() + CALS)), ("relationships", &tie)]).await;
    unconfirmed(&w).await;
    w.run("DELETE FROM people.email_decision WHERE email = 'cal@example.com'").await;
    // One that staff gave beside the file is not of the file.
    w.run(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT gen_random_uuid(), p.id, c.id, 'guardian', '{view}' FROM people.person p, people.person c
         WHERE p.first_name = 'Ada' AND c.first_name = 'Cal'",
    )
    .await;
    let path = format!("/v1/rights-to-confirm/{id}");
    let all = staff.get("/v1/rights-to-confirm").await.body;
    assert_eq!((all.as_array().unwrap().len(), &all[0]["id"], &all[0]["ready"], &all[0]["left_out"]), (1, &json!(id), &json!(1), &json!(1)), "{all}");
    let look = async || staff.get(&path).await.body;
    let shown = look().await;
    assert_eq!((&shown["ready"], &shown["email_undecided"], &shown["confirmed"]), (&json!(1), &json!(1), &json!(0)), "{shown}");
    let table = async |more: &str| {
        let page = staff.get(&format!("/v1/rights-to-confirm/page?where=import_id:any:{id}{more}")).await.body;
        page["rows"]
            .as_array()
            .unwrap_or_else(|| panic!("{page}"))
            .iter()
            .map(|r| format!("{} for {}: {}", r["holder"].as_str().unwrap(), r["person"].as_str().unwrap(), r["why"].as_str().unwrap()))
            .collect::<Vec<_>>()
    };
    assert_eq!(table("").await, ["Ada Moss for Ben Moss: ready", "Cal Moss for Ben Moss: email"]);
    assert_eq!(table("&where=why:any:ready").await, ["Ada Moss for Ben Moss: ready"]);
    assert_eq!(table("&where=why:any:email,child,club&sort=-club").await, ["Cal Moss for Ben Moss: email"]);
    assert_eq!(table("&search=cal").await, ["Cal Moss for Ben Moss: email"]);
    assert_eq!(table("&where=right:any:sign_for").await, Vec::<String>::new());
    // What the import confirms together does not stand in the other list, and what is left out does, with the reason.
    let others = async |more: &str| {
        let list = to_confirm(&staff, more).await;
        list.as_array()
            .unwrap()
            .iter()
            .map(|p| (p["name"].as_str().unwrap().to_string(), p["rights"].as_array().unwrap().iter().map(|r| r["why"].clone()).collect::<Vec<_>>()))
            .collect::<Vec<_>>()
    };
    let mut apart = others("?where=apart:is:yes").await;
    apart.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(apart, [("Ada Moss".into(), vec![json!(null)]), ("Cal Moss".into(), vec![json!("email")])], "the one that staff gave beside the file");
    assert_eq!(others("").await.iter().map(|p| p.1.len()).sum::<usize>(), 3);
    let body = |shown: &Value| json!({ "ready": shown["ready"], "as_of": shown["as_of"], "how": "Compared with the signed forms" });

    // Not a key, not from a screen that was left open, and not others than were counted.
    let program = with_key(&w.app, LOADS).await.with("idempotency-key", A_NEW_KEY);
    assert_eq!(program.send("POST", &path, Some(body(&shown))).await.status, 403);
    let more = json!({ "ready": 2, "as_of": shown["as_of"], "how": "x" });
    assert_eq!(staff.post(&path, more).await.status, 409);
    w.run("UPDATE people.relationship SET updated_at = now() WHERE NOT confirmed").await;
    assert_eq!(staff.post(&path, body(&shown)).await.status, 409, "something was changed since");
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(staff.post(&path, body(&look().await)).await.body["type"], "prove_again");
    w.run("UPDATE platform.staff_session SET proved_at = now()").await;
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE confirmed").await, 0);

    let r = staff.post(&path, body(&look().await)).await;
    assert_eq!((r.status.as_u16(), &r.body["state"], &r.body["asked"], &r.body["left"]), (202, &json!("running"), &json!(1), &json!(1)), "{}", r.body);
    // Not twice at the same time.
    let again = staff.post(&path, body(&look().await)).await;
    assert_eq!((again.status.as_u16(), &staff.get("/v1/rights-to-confirm").await.body[0]["running"]), (409, &json!(true)), "{}", again.body);
    go_on(&w).await.unwrap();
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
    let told = log(&w, "relationship.confirmed").await;
    assert_eq!(
        told.iter().map(|l| (l.0.as_str(), &l.2["reason"], &l.2["with_id"])).collect::<Vec<_>>(),
        [("Ada staff", &json!("Compared with the signed forms"), &json!(id)), ("Ben staff", &json!("Compared with the signed forms"), &json!(id))]
    );
    // The one with an email nobody decided about waits.
    let left = look().await;
    assert_eq!((&left["ready"], &left["email_undecided"], &left["confirmed"]), (&json!(0), &json!(1), &json!(1)));
    kept_right(&w).await;
    w.run("DELETE FROM people.relationship").await;
    let after = look().await;
    assert_eq!((&after["ready"], &after["email_undecided"], &after["run"]["state"]), (&json!(0), &json!(0), &json!("done")), "{after}");
    assert_eq!(staff.get("/v1/rights-to-confirm").await.body, json!([]));
    assert_eq!(staff.get(&format!("/v1/rights-to-confirm/{}", Uuid::now_v7())).await.status, 404);
    kept_right(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_confirmed_half_way_says_what_is_done_and_what_is_left(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let (id, _) = bring(&w, &browser(&w, &staff), &[("people", THREE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    // A thousand more children of the same import, so that it takes two calls.
    let more = format!(
        "WITH child AS (INSERT INTO people.person (id, first_name, last_name, birth_date) SELECT gen_random_uuid(), 'Kid', 'Moss ' || n, '2016-01-01' FROM generate_series(1, 1002) n RETURNING id),
           tie AS (INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT gen_random_uuid(), p.id, child.id, 'guardian', '{{view}}' FROM child, people.person p WHERE p.first_name = 'Ada' RETURNING id, version)
         INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id) SELECT 'more', 'relationships', id::text, 'x', id, version, '{id}' FROM tie"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(more)).execute(&w.app.pool).await.unwrap();
    unconfirmed(&w).await;
    // Two more of somebody whose email nobody has decided about, at the end.
    let cals = format!(
        "WITH tie AS (INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT ('ffffffff-ffff-4fff-bfff-fffffffffff' || row_number() OVER ())::uuid, p.id, c.id, 'guardian', '{{view}}' FROM people.person p, people.person c
           WHERE p.first_name = 'Cal' AND c.first_name IN ('Ada', 'Ben') RETURNING id, version)
         INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id) SELECT 'more', 'relationships', id::text, 'x', id, version, '{id}' FROM tie;
         INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'cal@example.com' FROM people.person WHERE first_name = 'Cal'"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(cals)).execute(&w.app.pool).await.unwrap();
    let path = format!("/v1/rights-to-confirm/{id}");
    let look = async || {
        let n = staff.get(&path).await.body;
        ((n["ready"].as_i64().unwrap(), n["confirmed"].as_i64().unwrap(), n["run"]["state"].as_str().map(String::from)), n)
    };
    let (counted, first) = look().await;
    assert_eq!(counted, (1003, 0, None));
    let r = staff.post(&path, json!({ "ready": 1003, "as_of": first["as_of"], "how": "Compared with the signed forms" })).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let running = || Some("running".to_string());

    // It breaks off at the very last one. Whoever opens the page sees how far it came, and that it is not done.
    w.run("CREATE FUNCTION people.breaks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'broken'; END $$").await;
    let last = "(SELECT id FROM people.relationship WHERE NOT id::text LIKE 'ffffffff-ffff%' ORDER BY id DESC LIMIT 1)";
    let stop = format!(
        "DO $$ BEGIN EXECUTE format('CREATE TRIGGER breaks BEFORE UPDATE OF confirmed ON people.relationship FOR EACH ROW WHEN (NEW.id = %L) EXECUTE FUNCTION people.breaks()', {last}); END $$"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(stop)).execute(&w.app.pool).await.unwrap();
    assert!(go_on(&w).await.is_err());
    let (now, n) = look().await;
    assert_eq!((now, &n["run"]["confirmed"], &n["run"]["left"]), ((3, 1000, running()), &json!(1000), &json!(3)));
    let all = staff.get("/v1/rights-to-confirm").await.body;
    assert_eq!((&all[0]["ready"], &all[0]["running"]), (&json!(3), &json!(true)), "{all}");
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE confirmed").await, 1000);
    assert_eq!(w.count("SELECT count(*) FROM platform.audit_log WHERE action = 'import.rights_confirmed'").await, 0, "it is not over");
    kept_right(&w).await;

    // One of the three is changed before it goes on. Nobody has looked at it like this, so it is left out.
    w.run("DROP TRIGGER breaks ON people.relationship").await;
    w.run("UPDATE people.relationship SET rights = '{view,book_for}', version = version + 1, updated_at = now() WHERE id = (SELECT id FROM people.relationship WHERE NOT confirmed ORDER BY id LIMIT 1)").await;
    w.run("UPDATE people.right_run SET worked_at = now() - interval '6 minutes'").await;
    harbor::unconfirmed::carry_on(&crate::common::program(&w.app).await).await.unwrap();
    go_on(&w).await.unwrap();
    let (now, n) = look().await;
    assert_eq!((now, &n["run"]["left"]), ((0, 1002, Some("done".into())), &json!(1)), "{n}");

    // Activity has what was confirmed, not what was asked for.
    let told: Vec<(Value, bool)> = sqlx::query_as(
        "SELECT l.after, l.actor ->> 'name' = u.name FROM platform.audit_log l JOIN people.right_run r ON r.import_id = l.subject_id JOIN platform.staff_user u ON u.id = (r.asked_by ->> 'id')::uuid
         WHERE l.action = 'import.rights_confirmed' AND l.subject_id::text = $1",
    )
    .bind(&id)
    .fetch_all(&w.app.pool)
    .await
    .unwrap();
    let import: String = sqlx::query_scalar("SELECT name FROM platform.import_batch WHERE id::text = $1").bind(&id).fetch_one(&w.app.pool).await.unwrap();
    // One changed on the way, and two were left out from the start.
    let line = json!({ "import": import, "confirmed": 1002, "left_out": 3, "stopped": false, "reason": "Compared with the signed forms" });
    assert_eq!(told, [(line, true)]);
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE confirmed").await, 1002);
    assert_eq!(w.count("SELECT count(DISTINCT subject_id) FROM platform.audit_log WHERE action = 'relationship.confirmed'").await, 1002);
    kept_right(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_people_who_confirm_one_import_at_the_same_moment_begin_it_once(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let (id, _) = bring(&w, &browser(&w, &staff), &[("people", THREE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    unconfirmed(&w).await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club)").await;
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&w.app.pool).await.unwrap();
    let (ivy, max) = (
        Browser::staff(&w.app, "ivy@example.com", &[("Front desk", None)]).await,
        Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![club]))]).await,
    );
    let path = format!("/v1/rights-to-confirm/{id}");
    let (one, two) = (ivy.get(&path).await.body, max.get(&path).await.body);
    let body = |n: &Value, how: &str| json!({ "ready": n["ready"], "as_of": n["as_of"], "how": how });
    assert_eq!((&one["ready"], &two["ready"], &two["running"]), (&json!(1), &json!(1), &json!(false)));

    // The import is held until both have asked, so that they really meet.
    let mut held = w.app.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM platform.import_batch WHERE id::text = $1 FOR UPDATE").bind(&id).execute(&mut *held).await.unwrap();
    let let_go = async {
        while w.count("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'").await < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        held.commit().await.unwrap();
    };
    let (a, b, ()) = tokio::join!(ivy.post(&path, body(&one, "Asked by one")), max.post(&path, body(&two, "Asked by the other")), let_go);
    let mut answers = [a.status.as_u16(), b.status.as_u16()];
    answers.sort_unstable();
    assert_eq!(answers, [202, 409], "{} {}", a.body, b.body);
    assert_eq!(w.count("SELECT count(*) FROM people.right_run").await, 1);
    // Both see that it goes on, also whoever does not look after all the clubs it was begun for.
    for who in [&ivy, &max] {
        assert_eq!(who.get(&path).await.body["running"], true);
    }
    let first = if a.status == 202 { "ivy" } else { "max" };
    let run = ivy.get(&path).await.body["run"].clone();
    assert_eq!((&run["state"], &run["by"], &run["asked"]), (&json!("running"), &json!(first), &json!(1)), "{run}");
    go_on(&w).await.unwrap();
    assert_eq!(w.count("SELECT count(*) FROM platform.audit_log WHERE action = 'import.rights_confirmed'").await, 1);
    assert_eq!(w.count("SELECT count(DISTINCT id) FROM platform.audit_log WHERE action = 'relationship.confirmed'").await, 2, "one for each of the two people");
    assert_eq!(ivy.get(&path).await.body["running"], false);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn confirming_an_import_ends_when_whoever_began_it_may_not_any_more(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let (id, _) = bring(&w, &browser(&w, &staff), &[("people", THREE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    unconfirmed(&w).await;
    let path = format!("/v1/rights-to-confirm/{id}");
    let n = staff.get(&path).await.body;
    assert_eq!(staff.post(&path, json!({ "ready": 1, "as_of": n["as_of"], "how": "Compared" })).await.status, 202);
    let other = Browser::staff(&w.app, "sam@example.com", &[("Administrator", None)]).await;
    w.run("UPDATE platform.staff_user SET disabled_at = now() WHERE id = (SELECT (asked_by ->> 'id')::uuid FROM people.right_run)").await;
    go_on(&w).await.unwrap();
    let n = other.get(&path).await.body;
    assert_eq!((&n["run"]["state"], &n["run"]["confirmed"], &n["ready"]), (&json!("stopped"), &json!(0), &json!(1)), "{n}");
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE confirmed").await, 0);
    // Somebody else may begin again.
    assert_eq!(other.post(&path, json!({ "ready": 1, "as_of": n["as_of"], "how": "Compared" })).await.status, 202);
    go_on(&w).await.unwrap();
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE confirmed").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_rights_of_an_import_that_reach_another_club_are_left_out(pool: PgPool) {
    let w = World::new(pool).await;
    let tie = format!("{TIE}R1,P1,P2,guardian,view sign_for,,\n");
    let (id, _) = bring(&w, &browser(&w, &w.staff().await), &[("people", THREE), ("relationships", &tie)]).await;
    unconfirmed(&w).await;
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT gen_random_uuid(), 'Tidewater South', time_zone, currency, country FROM platform.club").await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club WHERE name = 'Tidewater North')").await;
    w.run("INSERT INTO billing.account (id, person_id, club_id, currency) SELECT gen_random_uuid(), p.id, c.id, c.currency FROM people.person p, platform.club c WHERE p.first_name = 'Ada' AND c.name = 'Tidewater South'").await;
    let north: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater North'").fetch_one(&w.app.pool).await.unwrap();
    let max = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![north]))]).await;
    let shown = max.get(&format!("/v1/rights-to-confirm/{id}")).await.body;
    assert_eq!((&shown["ready"], &shown["other_clubs"]), (&json!(0), &json!(1)), "{shown}");
    let page = max.get(&format!("/v1/rights-to-confirm/page?where=import_id:any:{id}")).await.body;
    assert_eq!((page["rows"].as_array().unwrap().len(), &page["rows"][0]["why"]), (1, &json!("club")), "{page}");
    let sent = json!({ "ready": 1, "as_of": shown["as_of"], "how": "x" });
    assert_eq!(max.post(&format!("/v1/rights-to-confirm/{id}"), sent).await.status, 409);
    let ben = person(&w, "Ben").await;
    let here = async |who: &Browser| who.get(&format!("/v1/desk/people/{ben}/rights?club_id={north}")).await.body;
    // Who can is named: staff of this club who look after every club that has a say. Three at most, and nothing but the name.
    let south: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater South'").fetch_one(&w.app.pool).await.unwrap();
    w.run("UPDATE platform.staff_user SET disabled_at = now() WHERE name NOT IN ('max', 'ivy')").await;
    for (who, clubs) in [("sam", Some(vec![south])), ("noa", Some(vec![north])), ("kim", Some(vec![north, south])), ("ivy", None), ("eve", None)] {
        Browser::staff(&w.app, &format!("{who}@example.com"), &[("Front desk", clubs)]).await;
    }
    w.run("UPDATE platform.staff_user SET disabled_at = now() WHERE name = 'eve'").await;
    Browser::staff(&w.app, "zoe@example.com", &[("Front desk", None)]).await;
    w.run("UPDATE platform.staff_user SET name = email WHERE name = 'zoe'").await;
    let at = here(&max).await;
    assert_eq!((&at[0]["can_confirm"], &at[0]["who_can"], &at[0]["emails"]), (&json!(false), &json!(["ivy", "kim"]), &json!([])), "{at}");
    for more in ["abe", "bea"] {
        Browser::staff(&w.app, &format!("{more}@example.com"), &[("Front desk", None)]).await;
    }
    let at = here(&max).await;
    assert_eq!(at[0]["who_can"], json!(["abe", "bea", "ivy"]));
    assert!(!at.to_string().contains('@'), "{at}");

    // Once only their club knows the family, one press at the desk confirms it.
    w.run("DELETE FROM billing.account").await;
    let at = here(&max).await;
    assert_eq!((&at[0]["can_confirm"], &at[0]["who_can"], &at[0]["holder"]), (&json!(true), &json!([]), &json!("Ada Moss")), "{at}");
    let one = json!({ "people": [{ "person_id": at[0]["holder_id"], "emails": at[0]["emails"], "rights": [{ "id": at[0]["id"], "version": at[0]["version"] }] }], "how": "At the front desk" });
    let r = max.post("/v1/emails-to-confirm", one).await;
    assert_eq!(r.body["confirmed"], 1, "{}", r.body);
    assert_eq!((here(&max).await, w.count("SELECT count(*) FROM people.relationship WHERE confirmed").await), (json!([]), 1));
}

/// A change from the time in which Harbor ran this club, which the other system does not have yet. A later load keeps it and
/// takes the rest of the row.
async fn kept_beside(w: &World, file: &str, key: &str, before: Value, after: Value) {
    let (to, turn) = (Uuid::now_v7(), Uuid::now_v7());
    let sql = format!(
        "INSERT INTO platform.move (id, name, source, size, switch_on, billing_day) VALUES ('{to}', 'Tidewater North', 'old', 'small', '2030-01-01', 1);
         INSERT INTO platform.move_turn (id, move_id, what, name, started_by, state, switched_at, snapshot_key, returned_at)
           VALUES ('{turn}', '{to}', 'club', 'Tidewater North', '{STAFF}', 'back', now(), 'x', now());
         INSERT INTO platform.move_change (id, move_id, turn_id, file, harbor_id, source_key, kind, before, after)
           SELECT gen_random_uuid(), '{to}', '{turn}', file, target_id, source_key, 'changed', '{before}', '{after}' FROM platform.import_record WHERE file = '{file}' AND source_key = '{key}'"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&w.app.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_changed_here_is_not_decided_by_a_row_that_says_another(pool: PgPool) {
    let w = World::new(pool).await;
    brought(&w).await;
    w.run(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights, confirmed)
         SELECT gen_random_uuid(), p.id, b.id, 'guardian', '{view}', true FROM people.person p, people.person b WHERE p.first_name = 'Cal' AND b.first_name = 'Ben'",
    )
    .await;
    w.run("UPDATE people.person_contact SET value = 'other@example.com', version = version + 1 WHERE value = 'cal@example.com'").await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let says = |email: &str| format!("{MAIL}E3,P3,email,{email},false\n");
    let undecided =
        async || w.count("SELECT count(*) FROM people.email_decision d JOIN people.person p ON p.id = d.person_id WHERE p.first_name = 'Cal'").await == 0;
    // Left as it is here.
    bring(&w, &me, &[("people", THREE), ("contacts", &says("cal@example.com"))]).await;
    assert!(undecided().await);
    // Written again, with the email from here beside the rest of the row.
    kept_beside(&w, "contacts", "E3", json!({ "value": "cal@example.com" }), json!({ "value": "other@example.com" })).await;
    bring(&w, &me, &[("people", THREE), ("contacts", &says("cal@example.com"))]).await;
    assert_eq!(w.count("SELECT count(*) FROM people.person_contact WHERE value = 'other@example.com' AND NOT is_primary").await, 1);
    assert!(undecided().await);
    assert_eq!(sees(&w, "other@example.com").await, Vec::<String>::new());
    // A row that says the same as what stands.
    bring(&w, &me, &[("people", THREE), ("contacts", &says("other@example.com"))]).await;
    assert_eq!(sees(&w, "other@example.com").await, vec!["Ben"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_changed_here_is_not_confirmed_by_a_row_that_says_less(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let says = |rights: &str, from: &str| format!("{TIE}R1,P1,P2,guardian,{rights},{from},\n");
    bring(&w, &me, &[("people", THREE), ("relationships", &says("view", ""))]).await;
    w.run("UPDATE people.relationship SET rights = '{book_for,view}', confirmed = false, version = version + 1").await;
    let waits = "SELECT count(*) FROM people.relationship WHERE NOT confirmed AND rights @> '{book_for,view}'";
    // Left as it is here.
    bring(&w, &me, &[("people", THREE), ("relationships", &says("view", "2020-01-01"))]).await;
    assert_eq!(w.count(waits).await, 1);
    // Written again, with the rights from here beside the rest of the row.
    kept_beside(&w, "relationships", "R1", json!({ "rights": ["view"] }), json!({ "rights": ["book_for", "view"] })).await;
    bring(&w, &me, &[("people", THREE), ("relationships", &says("view", "2020-01-01"))]).await;
    assert_eq!(w.count("SELECT count(*) FROM people.relationship WHERE NOT confirmed AND rights @> '{book_for,view}' AND starts_on = '2020-01-01'").await, 1);
    assert_eq!(sees(&w, "ada@example.com").await, Vec::<String>::new());
    // A row that says the same as what stands.
    bring(&w, &me, &[("people", THREE), ("relationships", &says("book_for view", "2020-01-01"))]).await;
    assert_eq!(sees(&w, "ada@example.com").await, vec!["Ben"]);
}

/// Dee Ames and Cal Moss hold rights over Ben, each with an email nobody has decided about. A key brought Cal's.
async fn two_to_confirm(w: &World) -> (Uuid, Uuid) {
    brought(w).await;
    w.run("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES (gen_random_uuid(), 'Dee', 'Ames', '1985-01-01')").await;
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'dee@example.com' FROM people.person WHERE first_name = 'Dee'").await;
    w.run(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights, confirmed)
         SELECT gen_random_uuid(), p.id, b.id, 'guardian', '{view}', true FROM people.person p, people.person b WHERE p.first_name IN ('Cal', 'Dee') AND b.first_name = 'Ben'",
    )
    .await;
    (person(w, "Cal").await, person(w, "Dee").await)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_see_whose_email_nobody_decided_about_and_confirm_several(pool: PgPool) {
    let w = World::new(pool).await;
    let (cal, dee) = two_to_confirm(&w).await;
    let staff = w.staff().await;
    let list = to_confirm(&staff, "").await;
    let said = |p: &Value| (p["name"].as_str().unwrap().to_string(), p["emails"].clone(), p["acts_for"].clone(), p["from_a_program"].as_bool().unwrap());
    assert_eq!(
        list.as_array().unwrap().iter().map(said).collect::<Vec<_>>(),
        vec![
            ("Cal Moss".to_string(), json!(["cal@example.com"]), json!(["Ben Moss"]), true),
            ("Dee Ames".into(), json!(["dee@example.com"]), json!(["Ben Moss"]), false),
        ],
        "those from a key first: {list}"
    );
    assert_eq!((&list[0]["id"], &list[0]["email"], &list[0]["shared"], &list[0]["why"]), (&json!(cal), &json!("cal@example.com"), &json!([]), &json!(null)));
    let first = staff.get("/v1/emails-to-confirm/page?limit=1").await.body;
    assert_eq!((&first["rows"][0]["id"], &first["total"]), (&json!(cal), &json!({ "count": 2, "exact": true })), "{first}");
    let next = to_confirm(&staff, &format!("?after={}", first["next"].as_str().unwrap())).await;
    assert_eq!((next.as_array().unwrap().len(), &next[0]["id"]), (1, &json!(dee)));
    let found =
        async |more: &str| to_confirm(&staff, more).await.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(found("?search=dee@example").await, ["Dee Ames"]);
    assert_eq!(found("?sort=name").await, ["Dee Ames", "Cal Moss"]);
    assert_eq!(found("?where=from_a_program:is:yes").await, ["Cal Moss"]);
    assert_eq!(found("?where=open:any:right").await, Vec::<String>::new());
    assert_eq!(found("?where=open:any:email&where=why:any:ready&where=right:any:view").await, ["Cal Moss", "Dee Ames"]);
    assert_eq!(found("?where=why:any:child,club").await, Vec::<String>::new());

    let both = |cals: &[&str]| json!({ "people": [{ "person_id": cal, "emails": cals }, { "person_id": dee, "emails": ["Dee@example.com"] }], "how": "Compared with the signed forms" });
    let by_key = with_key(&w.app, LOADS).await.with("idempotency-key", A_NEW_KEY);
    assert_eq!(by_key.send("POST", "/v1/emails-to-confirm", Some(both(&["cal@example.com"]))).await.status, 403);
    // One that was not on the screen leaves that person as they were.
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'cal.too@example.com' FROM people.person WHERE first_name = 'Cal'").await;
    let r = staff.post("/v1/emails-to-confirm", both(&["cal@example.com"])).await;
    assert_eq!((r.status.as_u16(), r.body["confirmed"].as_i64(), &r.body["refused"][0]["person_id"]), (200, Some(1), &json!(cal)), "{}", r.body);
    assert!(r.body["refused"][0]["detail"].as_str().unwrap().contains("cal.too@example.com"), "{}", r.body);
    assert_eq!((sees(&w, "cal@example.com").await, sees(&w, "dee@example.com").await), (vec![], vec!["Ben".to_string()]));
    let r = staff.post("/v1/emails-to-confirm", both(&["cal@example.com", "cal.too@example.com"])).await;
    assert_eq!((r.body["confirmed"].as_i64(), sees(&w, "cal.too@example.com").await), (Some(2), vec!["Ben".to_string()]), "{}", r.body);
    assert_eq!(to_confirm(&staff, "").await, json!([]));
    let told = log(&w, "person.email_decided").await;
    assert_eq!(told.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), vec!["Cal staff", "Dee staff"], "one line each: {told:?}");
    assert!(told.iter().all(|l| l.2["reason"] == "Compared with the signed forms"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn confirming_emails_takes_a_fresh_sign_in_and_every_club(pool: PgPool) {
    let w = World::new(pool).await;
    let (cal, _) = two_to_confirm(&w).await;
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT gen_random_uuid(), 'Tidewater South', time_zone, currency, country FROM platform.club").await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club WHERE name = 'Tidewater South') WHERE first_name = 'Ben'").await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club WHERE name = 'Tidewater North') WHERE first_name = 'Cal'").await;
    let north: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater North'").fetch_one(&w.app.pool).await.unwrap();
    let max = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![north]))]).await;
    let list = to_confirm(&max, "").await;
    assert_eq!(
        (list.as_array().unwrap().len(), &list[0]["id"], &list[0]["acts_for"], &list[0]["why"]),
        (1, &json!(cal), &json!([]), &json!("club")),
        "Ben is of another club: {list}"
    );
    assert_eq!(to_confirm(&max, "?where=why:any:ready").await, json!([]));
    let one = json!({ "people": [{ "person_id": cal, "emails": ["cal@example.com"] }], "how": "x" });
    let r = max.post("/v1/emails-to-confirm", one.clone()).await;
    assert_eq!((r.body["confirmed"].as_i64(), sees(&w, "cal@example.com").await), (Some(0), vec![]), "{}", r.body);
    let staff = w.staff().await;
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(staff.post("/v1/emails-to-confirm", one).await.body["type"], "prove_again");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_a_key_put_on_somebody_else_is_not_decided_by_the_old_files(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let ivy = browser(&w, &staff);
    let people = format!("{THREE}P4,Mal,Reed,1982-02-03\n");
    let mail = |label: &str| format!("id,person_id,kind,value,is_primary,label\nE1,P1,email,ada@example.com,true,\nE9,P4,email,mal@example.com,true,{label}\n");
    let first = mail("");
    bring(&w, &ivy, &[("people", &people), ("contacts", &first)]).await;
    let (cal, mal) = (person(&w, "Cal").await, person(&w, "Mal").await);
    let contact = key.get(&format!("/v1/people/{mal}")).await.body["contacts"][0]["id"].as_str().unwrap().to_string();
    let moved = Folder::from([
        ("harbor.json".to_string(), manifest("harbor").into_bytes()),
        ("contacts.csv".into(), format!("id,person_id,kind,value,is_primary\n{contact},{cal},email,mal@example.com,true\n").into_bytes()),
    ]);
    let id = check_folder(&w, &key, &moved).await;
    load(&w, &ivy, &id, true).await;
    assert_eq!((emails(&w, "Cal").await, emails(&w, "Mal").await), (vec!["mal@example.com".to_string()], vec![]));
    // The same files again, and one that says something else about the row, which stays as it is here.
    for label in ["", "home"] {
        bring(&w, &ivy, &[("people", &people), ("contacts", &mail(label))]).await;
        let shown = staff.get(&format!("/v1/people/{cal}")).await.body;
        assert_eq!(shown["contacts"][0]["decided"], false, "the files say that it is Mal's: {shown}");
    }
    let r = give(&w, &staff, json!({})).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (409, Some("email_undecided")), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn allowing_rights_names_the_emails_that_were_on_the_screen(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let (id, _) = bring(&w, &key, &[("people", THREE), ("relationships", &format!("{TIE}R1,P3,P2,guardian,view,,\n"))]).await;
    let ask = waiting(&key, &id).await[0].0;
    // It arrives while somebody reads the list.
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'cal@example.com' FROM people.person WHERE first_name = 'Cal'").await;
    let cal = person(&w, "Cal").await;
    let allow = async |emails: Value| staff.post(&format!("/v1/imports/{id}/waiting"), json!({ "ids": [ask], "allow": true, "emails": emails })).await;
    for sent in [
        json!([]),
        json!([{ "person_id": cal, "emails": ["other@example.com"] }]),
        json!([{ "person_id": person(&w, "Ada").await, "emails": ["cal@example.com"] }]),
    ] {
        let r = allow(sent.clone()).await;
        assert_eq!((r.status.as_u16(), r.body["type"].as_str(), rights(&w).await.len()), (409, Some("email_undecided"), 0), "{sent}: {}", r.body);
    }
    let r = allow(json!([{ "person_id": cal, "emails": ["cal@example.com"] }])).await;
    assert_eq!((r.body["settled"].as_i64(), sees(&w, "cal@example.com").await), (Some(1), vec!["Ben".to_string()]), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_and_an_answer_at_the_same_moment_both_finish(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let tie = |rights: &str| format!("{TIE}R1,P3,P2,guardian,{rights},,\n");
    let (first, _) = bring(&w, &key, &[("people", THREE), ("relationships", &tie("view"))]).await;
    let ask = waiting(&key, &first).await;
    let second = check(&w, &key, &[("relationships", &tie("view book_for"))]).await;
    // Somebody else has Cal's record for a moment. The import waits for it, then the answer waits too.
    let mut other = w.app.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM people.person WHERE first_name = 'Cal' FOR UPDATE").execute(&mut *other).await.unwrap();
    let ends = async {
        until_waiting(&w, 2).await;
        other.commit().await.unwrap();
    };
    let answers = async {
        until_waiting(&w, 1).await;
        settle(&staff, &first, &ask, true).await
    };
    let (done, answer, ()) = tokio::join!(load(&w, &key, &second, false), answers, ends);
    assert_eq!((done["state"].as_str(), answer.status.as_u16()), (Some("done"), 200), "{}", answer.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_record_made_on_a_screen_left_open_has_an_undecided_email(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    w.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    let new = json!({ "first_name": "Eli", "last_name": "Reed", "birth_date": "1985-01-01", "email": "eli@example.com" });
    let made = staff.post("/v1/people", new).await;
    assert_eq!(made.status, 201, "nobody is kept from adding somebody: {}", made.body);
    let shown = staff.get(&format!("/v1/people/{}", made.body["id"].as_str().unwrap())).await.body;
    assert_eq!(shown["contacts"][0]["decided"], false, "{shown}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_becomes_a_child_unasked_when_somebody_holds_rights_over_them(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let homes = "id,name,primary_person_id\nH1,Moss,P1\n";
    let place = "id,household_id,person_id,role\nM1,H1,P1,primary\nM2,H1,P3,child\n";
    let was = format!("{CAL},\n");
    bring(&w, &key, &[("people", &was)]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    // They have no email, and the rights lie idle as long as they are an adult.
    let tie = json!({ "from_person_id": ada, "to_person_id": cal, "kind": "partner", "rights": ["view"] });
    let r = staff.post("/v1/relationships", tie).await;
    assert_eq!((r.status.as_u16(), w.count(GROWN).await), (201, 1), "{}", r.body);
    assert_eq!(sees(&w, "ada@example.com").await, Vec::<String>::new());
    for (what, row, more) in
        [("category", "Junior,", vec![]), ("said", ",false", vec![]), ("place", ",", vec![("households", homes), ("household_members", place)])]
    {
        let people = format!("{CAL}{row}\n");
        let mut files = vec![("people", people.as_str())];
        files.extend(more);
        let (id, _) = bring(&w, &key, &files).await;
        assert_eq!((w.count(GROWN).await, sees(&w, "ada@example.com").await), (1, vec![]), "{what}");
        let says: Vec<String> = waiting(&key, &id).await.into_iter().map(|a| a.1).collect();
        assert_eq!(says, vec!["Cal Moss is a child in the files, so Ada Moss could act for them."], "{what}");
        w.run("UPDATE people.person SET adult_said = NULL, category = NULL WHERE first_name = 'Cal'").await;
        w.run("TRUNCATE people.household_member, people.household, platform.import_ask").await;
        w.run("DELETE FROM platform.import_record WHERE source_key IN ('H1', 'M1', 'M2')").await;
        bring(&w, &key, &[("people", &was)]).await;
    }
    let version: i32 = sqlx::query_scalar("SELECT version FROM people.person WHERE id = $1").bind(cal).fetch_one(&w.app.pool).await.unwrap();
    let by_key = Client { app: w.app.clone(), headers: key.headers.clone() }.with("if-match", &format!("\"{version}\""));
    assert_eq!(by_key.send("PATCH", &format!("/v1/people/{cal}"), Some(json!({ "category": "Junior" }))).await.status, 403);
    let home = staff.post("/v1/households", json!({ "name": "Moss", "person_id": ada })).await.body;
    let by_key = Client { app: w.app.clone(), headers: key.headers.clone() }.with("if-match", &format!("\"{}\"", home["version"]));
    let child = json!({ "person_id": cal, "role": "child" });
    assert_eq!(by_key.send("POST", &format!("/v1/households/{}/people", home["id"].as_str().unwrap()), Some(child)).await.status, 403);
    assert_eq!(w.count(GROWN).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_household_and_a_company_give_no_rights(pool: PgPool) {
    let w = World::new(pool).await;
    let key = brought(&w).await;
    let staff = w.staff().await;
    let homes = "id,name,primary_person_id\nH1,Moss,P3\n";
    let places = "id,household_id,person_id,role\nM1,H1,P3,primary\nM2,H1,P2,child\n";
    let (_, done) = bring(&w, &key, &[("people", THREE), ("households", homes), ("household_members", places)]).await;
    assert_eq!(done["waiting"], 0, "{done}");
    let company = staff.post("/v1/companies", json!({ "name": "Gull Boatyard", "contact_email": "cal@example.com" })).await.body;
    let listed = json!({ "people": [{ "email": "cal@example.com" }, { "email": "ben@example.com", "name": "Ben Moss" }] });
    let r = staff.post(&format!("/v1/companies/{}/people", company["id"].as_str().unwrap()), listed).await;
    assert!(r.status.is_success(), "{}", r.body);
    assert_eq!(sees(&w, "cal@example.com").await, Vec::<String>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn answers_keep_the_name_of_whoever_gave_them(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, ivy) = (key(&w).await, browser(&w, &w.staff().await));
    let text = "Member ID,First Name,Last Name,Date of Birth\n1,Dee,Reed,1990-01-01\n";
    let send = async |name: &str| {
        let made = ivy.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": name, "size": text.len() }] }))).await;
        let id = made.body["id"].as_str().unwrap().to_string();
        w.app.files.put(&format!("imports/{id}/0"), text.into()).await.unwrap();
        ivy.send("POST", &format!("/v1/imports/{id}/check"), None).await;
        crate::common::program(&w.app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
        id
    };
    let first = send("members 1.csv").await;
    let path = format!("/v1/imports/{first}/mapping");
    let mut recipe = ivy.get(&path).await.body["recipe"].clone();
    recipe["defaults"] = json!({ "club": "Tidewater", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" });
    recipe["source"] = json!("tidewater-old");
    assert_eq!(key.send("PUT", &path, Some(recipe)).await.status, 202);
    crate::common::program(&w.app).await.run(Job::Check(first.parse().unwrap()), None).await.unwrap();
    load(&w, &key, &first, false).await;
    let second = send("members 2.csv").await;
    let name: String =
        sqlx::query_scalar("SELECT mapped_by ->> 'name' FROM platform.import_batch WHERE id = $1::uuid").bind(&first).fetch_one(&w.app.pool).await.unwrap();
    let seen = ivy.get(&format!("/v1/imports/{second}/mapping")).await.body;
    assert_eq!((&seen["remembered"], seen["remembered_by"].as_str()), (&json!(true), Some(name.as_str())), "{seen}");

    // A delivery that Harbor matched by itself has them from the same key, also when a person presses Load.
    let batch = Uuid::now_v7();
    sqlx::query(
        "WITH f AS (INSERT INTO platform.feed (id, source) VALUES (gen_random_uuid(), 'tidewater-old') RETURNING id)
         INSERT INTO platform.import_batch (id, name, state, started_by, source, feed_id) SELECT $1, 'x', 'checking', b.started_by, b.source, f.id FROM f, platform.import_batch b WHERE b.id = $2::uuid",
    )
    .bind(batch)
    .bind(&first)
    .execute(&w.app.pool)
    .await
    .unwrap();
    let files = Folder::from([("members 1.csv".to_string(), text.as_bytes().to_vec())]);
    assert!(harbor::moves::feeds::recipe(&w.app, batch, &files).await.unwrap().is_some());
    let by: Option<String> =
        sqlx::query_scalar("SELECT mapped_by ->> 'name' FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(by, Some(name));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_list_tells_nothing_about_another_club(pool: PgPool) {
    let w = World::new(pool).await;
    let (_, dee) = two_to_confirm(&w).await;
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT gen_random_uuid(), 'Tidewater South', time_zone, currency, country FROM platform.club").await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club WHERE name = CASE first_name WHEN 'Cal' THEN 'Tidewater South' ELSE 'Tidewater North' END)").await;
    let north: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater North'").fetch_one(&w.app.pool).await.unwrap();
    let max = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![north]))]).await;
    let list = to_confirm(&max, "").await;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["id"]), (1, &json!(dee)), "{list}");
    assert_eq!(to_confirm(&max, "?search=cal").await, json!([]));
    // An email that somebody of the other club has too is not counted with them.
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'dee@example.com' FROM people.person WHERE first_name = 'Cal'").await;
    assert_eq!(to_confirm(&max, "").await[0]["shared"], json!([]));
    let all = to_confirm(&w.staff().await, "?search=dee").await;
    assert_eq!(all[0]["shared"], json!([{ "email": "dee@example.com", "people": 2 }]), "{all}");
    kept_right(&w).await;
    let writes = with_key(&w.app, &["people.write"]).await;
    assert_eq!(writes.get("/v1/emails-to-confirm/page").await.status, 403);
    // The answer to a confirmation names emails too.
    w.run("INSERT INTO platform.role (name, permissions) VALUES ('Writes', '{people.write}')").await;
    let kit = Browser::staff(&w.app, "kit@example.com", &[("Writes", Some(vec![north]))]).await;
    let r = kit.post("/v1/emails-to-confirm", json!({ "people": [{ "person_id": dee, "emails": [] }], "how": "x" })).await;
    assert_eq!(r.status, 403, "{}", r.body);
}

/// More rights confirm those that are there, so it takes the clubs that the list asks for.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn more_rights_confirm_the_others_only_for_whoever_may_confirm(pool: PgPool) {
    let w = World::new(pool).await;
    let (cal, _) = two_to_confirm(&w).await;
    w.run("INSERT INTO people.email_decision (person_id, email, decided_by) SELECT id, 'cal@example.com', '{}' FROM people.person WHERE first_name = 'Cal'")
        .await;
    w.run("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT gen_random_uuid(), 'Tidewater South', time_zone, currency, country FROM platform.club").await;
    w.run("UPDATE people.person SET home_club_id = (SELECT id FROM platform.club WHERE name = 'Tidewater North')").await;
    w.run("INSERT INTO people.person (id, first_name, last_name, birth_date, home_club_id) SELECT gen_random_uuid(), 'Fay', 'Moss', '2017-01-01', id FROM platform.club WHERE name = 'Tidewater South'").await;
    w.run(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights, confirmed)
         SELECT gen_random_uuid(), p.id, b.id, 'guardian', '{view}', true FROM people.person p, people.person b WHERE p.first_name = 'Cal' AND b.first_name = 'Fay'",
    )
    .await;
    w.run("UPDATE people.relationship r SET confirmed = false FROM people.person b WHERE b.id = r.to_person_id AND b.first_name = 'Ben'").await;
    let north: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater North'").fetch_one(&w.app.pool).await.unwrap();
    let max = Browser::staff(&w.app, "max@example.com", &[("Front desk", Some(vec![north]))]).await;
    let sql =
        "SELECT r.id, r.version FROM people.relationship r JOIN people.person b ON b.id = r.to_person_id WHERE r.from_person_id = $1 AND b.first_name = 'Ben'";
    let (tie, version): (Uuid, i32) = sqlx::query_as(sql).bind(cal).fetch_one(&w.app.pool).await.unwrap();
    let more = async |who: &Browser| {
        who.send("PATCH", &format!("/v1/relationships/{tie}"), Some(version.into()), Some(json!({ "rights": ["view", "book_for"] }))).await
    };
    let r = more(&max).await;
    assert_eq!(
        (r.status.as_u16(), r.body["type"].as_str(), sees(&w, "cal@example.com").await),
        (403, Some("other_club"), vec!["Fay".to_string()]),
        "{}",
        r.body
    );
    let r = more(&w.staff().await).await;
    assert_eq!((r.status.as_u16(), sees(&w, "cal@example.com").await), (200, vec!["Ben".to_string(), "Fay".into()]), "{}", r.body);
}

/// How many wait for somebody else's change, once there are this many.
async fn until_waiting(w: &World, many: i64) {
    let count = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
    for _ in 0..200 {
        if w.count(count).await >= many {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("never {many} waiting");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn moving_out_takes_people_before_places(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let homes = "id,name,primary_person_id\nH1,Moss,P1\n";
    let places = "id,household_id,person_id,role\nM1,H1,P1,primary\nM3,H1,P3,partner\n";
    bring(&w, &browser(&w, &staff), &[("people", THREE), ("households", homes), ("household_members", places)]).await;
    let ada = person(&w, "Ada").await;
    // As an import does it: whom a row is about first, then the row.
    let mut other = w.app.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM people.person WHERE first_name = 'Cal' FOR UPDATE").execute(&mut *other).await.unwrap();
    let imports = async {
        until_waiting(&w, 1).await;
        let place = sqlx::query("SELECT 1 FROM people.household_member WHERE person_id = $1 FOR UPDATE").bind(ada).execute(&mut *other).await;
        other.commit().await.unwrap();
        place
    };
    let start = staff.post("/v1/households", json!({ "name": "New", "person_id": ada, "leave_others": true }));
    let (made, place) = tokio::join!(start, imports);
    assert!(place.is_ok(), "neither is stopped: {place:?}");
    assert_eq!(made.status, 201, "{}", made.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_the_database_ends_for_another_says_to_try_again(pool: PgPool) {
    let w = World::new(pool).await;
    let (cal, dee) = two_to_confirm(&w).await;
    let staff = w.staff().await;
    let (first, last) = (cal.min(dee), cal.max(dee));
    let mut other = w.app.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL deadlock_timeout = '60s'").execute(&mut *other).await.unwrap();
    let hold = "SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE";
    sqlx::query(hold).bind(last).execute(&mut *other).await.unwrap();
    // The other way round, so one of them has to give way, and it is the request.
    let crosses = async {
        until_waiting(&w, 1).await;
        sqlx::query(hold).bind(first).execute(&mut *other).await.unwrap();
        other.rollback().await.unwrap();
    };
    let both = json!({ "people": [{ "person_id": cal, "emails": ["cal@example.com"] }, { "person_id": dee, "emails": ["dee@example.com"] }], "how": "x" });
    let (r, ()) = tokio::join!(staff.post("/v1/emails-to-confirm", both), crosses);
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (409, Some("conflict")), "{}", r.body);
}

/// Two calls that both need somebody whom another change holds, so that they come in this order.
async fn in_this_order<A, B>(w: &World, who: Uuid, first: impl Future<Output = A>, second: impl Future<Output = B>) -> (A, B) {
    let mut other = w.app.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(who).execute(&mut *other).await.unwrap();
    let then = async {
        until_waiting(w, 1).await;
        second.await
    };
    let ends = async {
        until_waiting(w, 2).await;
        other.commit().await.unwrap();
    };
    let (a, b, ()) = tokio::join!(first, then, ends);
    (a, b)
}

/// A row of Cal that was added while Harbor ran the club, which goes back to its old system. Gives back where to settle it.
async fn added_here(w: &World, file: &str, id: Uuid) -> String {
    let (to, turn, change) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let sql = format!(
        "INSERT INTO platform.move (id, name, club_id, source, size, switch_on, billing_day) SELECT '{to}', name, id, 'old', 'small', '2030-01-01', 1 FROM platform.club;
         INSERT INTO platform.move_turn (id, move_id, what, name, started_by, state, switched_at, snapshot_key, returned_at)
           VALUES ('{turn}', '{to}', 'club', 'Tidewater North', '{STAFF}', 'back', now(), 'x', now());
         INSERT INTO platform.move_change (id, move_id, turn_id, file, harbor_id, person_id, kind, before, after)
           SELECT '{change}', '{to}', '{turn}', '{file}', '{id}', id, 'added', '{{}}', '{{}}' FROM people.person WHERE first_name = 'Cal'"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&w.app.pool).await.unwrap();
    format!("/v1/moves/{to}/changes/{change}")
}

async fn take_out(staff: &Browser, path: &str) -> Reply {
    staff.send("PUT", path, Some(1), Some(json!({ "state": "theirs" }))).await
}

const CALS_MAIL: &str = "SELECT id FROM people.person_contact WHERE value = 'cal@example.com'";
const LIVE: &str = "SELECT count(*) FROM people.person_contact WHERE value LIKE 'cal%' AND ended_at IS NULL";
const DECIDED: &str = "SELECT count(*) FROM people.email_decision WHERE email LIKE 'cal%'";

async fn an_email_taken_out_while_it_is_confirmed(pool: PgPool, confirmed_first: bool) {
    let w = World::new(pool).await;
    let (cal, _) = two_to_confirm(&w).await;
    let staff = w.staff().await;
    let mail: Uuid = sqlx::query_scalar(CALS_MAIL).fetch_one(&w.app.pool).await.unwrap();
    let path = added_here(&w, "contacts", mail).await;
    let body = json!({ "people": [{ "person_id": cal, "emails": ["cal@example.com"] }], "how": "Signed form" });
    let (confirm, take) = (staff.post("/v1/emails-to-confirm", body), take_out(&staff, &path));
    let (said, taken) = if confirmed_first {
        in_this_order(&w, cal, confirm, take).await
    } else {
        let (taken, said) = in_this_order(&w, cal, take, confirm).await;
        (said, taken)
    };
    assert_eq!((said.status.as_u16(), taken.status.as_u16()), (200, 200), "{} {}", said.body, taken.body);
    assert_eq!((w.count(LIVE).await, w.count(DECIDED).await), (0, 0));
    // Added again, it is undecided.
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'cal@example.com' FROM people.person WHERE first_name = 'Cal'").await;
    assert_eq!(sees(&w, "cal@example.com").await, Vec::<String>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_confirmed_and_then_taken_out_leaves_no_decision(pool: PgPool) {
    an_email_taken_out_while_it_is_confirmed(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_taken_out_and_then_confirmed_leaves_no_decision(pool: PgPool) {
    an_email_taken_out_while_it_is_confirmed(pool, false).await;
}

async fn an_email_taken_out_while_it_is_loaded(pool: PgPool, loaded_first: bool) {
    let w = World::new(pool).await;
    brought(&w).await;
    let (staff, cal) = (w.staff().await, person(&w, "Cal").await);
    let me = browser(&w, &staff);
    let mail: Uuid = sqlx::query_scalar(CALS_MAIL).fetch_one(&w.app.pool).await.unwrap();
    let path = added_here(&w, "contacts", mail).await;
    // Files of Harbor itself name the row by its own number.
    let files = Folder::from([
        ("harbor.json".to_string(), manifest("harbor").into_bytes()),
        ("contacts.csv".into(), format!("id,person_id,kind,value,is_primary\n{mail},{cal},email,cal.new@example.com,true\n").into_bytes()),
    ]);
    let id = check_folder(&w, &me, &files).await;
    let (loads, take) = (load(&w, &me, &id, true), take_out(&staff, &path));
    let taken = if loaded_first { in_this_order(&w, cal, loads, take).await.1 } else { in_this_order(&w, cal, take, loads).await.0 };
    assert_eq!(taken.status, 200, "{}", taken.body);
    assert_eq!((w.count(LIVE).await, w.count(DECIDED).await), (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_loaded_and_then_taken_out_leaves_no_decision(pool: PgPool) {
    an_email_taken_out_while_it_is_loaded(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_taken_out_and_then_loaded_leaves_no_decision(pool: PgPool) {
    an_email_taken_out_while_it_is_loaded(pool, false).await;
}

/// Makes one of two records, with everything on the screen confirmed.
async fn join(staff: &Browser, keep: Uuid, gone: Uuid) -> Reply {
    let both = staff.get(&format!("/v1/people/{keep}/merge/{gone}")).await.body;
    let body = json!({ "other_id": gone, "other_version": both["other"]["version"], "reason": "Same card", "emails": both["undecided"] });
    staff.send("POST", &format!("/v1/people/{keep}/merge"), both["keep"]["version"].as_i64(), Some(body)).await
}

async fn an_email_taken_out_while_two_records_become_one(pool: PgPool, joined_first: bool) {
    let w = World::new(pool).await;
    two_to_confirm(&w).await;
    let staff = w.staff().await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    let mail: Uuid = sqlx::query_scalar(CALS_MAIL).fetch_one(&w.app.pool).await.unwrap();
    let path = added_here(&w, "contacts", mail).await;
    let (joins, take) = (join(&staff, ada, cal), take_out(&staff, &path));
    let (joined, taken) = if joined_first {
        in_this_order(&w, cal, joins, take).await
    } else {
        let (taken, joined) = in_this_order(&w, cal, take, joins).await;
        (joined, taken)
    };
    assert_eq!((joined.status.as_u16(), taken.status.as_u16()), (200, 200), "{} {}", joined.body, taken.body);
    assert_eq!((w.count(LIVE).await, w.count(DECIDED).await), (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_joined_and_then_taken_out_leaves_no_decision(pool: PgPool) {
    an_email_taken_out_while_two_records_become_one(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_taken_out_and_then_joined_leaves_no_decision(pool: PgPool) {
    an_email_taken_out_while_two_records_become_one(pool, false).await;
}

/// Ada can sign for Ben and Cal can book for him, both confirmed. Gives back the right of Cal.
async fn two_over_ben(w: &World) -> Uuid {
    bring(w, &browser(w, &w.staff().await), &[("people", THREE)]).await;
    w.run(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights, confirmed)
         SELECT gen_random_uuid(), p.id, b.id, 'guardian', CASE p.first_name WHEN 'Ada' THEN '{sign_for}'::text[] ELSE '{book_for}' END, true
         FROM people.person p, people.person b WHERE p.first_name IN ('Ada', 'Cal') AND b.first_name = 'Ben'",
    )
    .await;
    sqlx::query_scalar("SELECT id FROM people.relationship WHERE rights = '{book_for}'").fetch_one(&w.app.pool).await.unwrap()
}

async fn held(w: &World, who: Uuid) -> Vec<(String, bool)> {
    let sql =
        "SELECT array_to_string(ARRAY(SELECT unnest(rights) ORDER BY 1), ' '), confirmed FROM people.relationship WHERE from_person_id = $1 AND rights <> '{}'";
    sqlx::query_as(sql).bind(who).fetch_all(&w.app.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_taken_out_does_not_go_on_in_the_record_that_is_kept(pool: PgPool) {
    let w = World::new(pool).await;
    let path = added_here(&w, "relationships", two_over_ben(&w).await).await;
    let staff = w.staff().await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    let (taken, joined) = in_this_order(&w, cal, take_out(&staff, &path), join(&staff, ada, cal)).await;
    assert_eq!((taken.status.as_u16(), joined.status.as_u16()), (200, 200), "{} {}", taken.body, joined.body);
    assert_eq!(held(&w, ada).await, [("sign_for".to_string(), true)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_that_became_part_of_another_is_not_said_to_be_taken_out(pool: PgPool) {
    let w = World::new(pool).await;
    let path = added_here(&w, "relationships", two_over_ben(&w).await).await;
    let staff = w.staff().await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    let (joined, taken) = in_this_order(&w, cal, join(&staff, ada, cal), take_out(&staff, &path)).await;
    assert_eq!((joined.status.as_u16(), taken.status.as_u16()), (200, 409), "{} {}", joined.body, taken.body);
    assert!(taken.body["detail"].as_str().unwrap().contains("Ada Moss still has a right over Ben Moss"), "{}", taken.body);
    assert_eq!(held(&w, ada).await, [("book_for sign_for".to_string(), true)]);
    assert_eq!(w.count("SELECT count(*) FROM platform.move_change WHERE state = 'open'").await, 1);
}

async fn a_right_taken_out_while_it_is_confirmed(pool: PgPool, confirmed_first: bool) {
    let w = World::new(pool).await;
    let tie = two_over_ben(&w).await;
    w.run("UPDATE people.relationship SET confirmed = false WHERE rights = '{book_for}'").await;
    // With a last day, which holds until then.
    w.run("UPDATE people.relationship SET ends_on = '2040-01-01' WHERE rights = '{book_for}'").await;
    let path = added_here(&w, "relationships", tie).await;
    let (staff, cal) = (w.staff().await, person(&w, "Cal").await);
    let body = json!({ "people": [{ "person_id": cal, "rights": [{ "id": tie, "version": 1 }] }], "how": "Signed form" });
    let (confirm, take) = (staff.post("/v1/emails-to-confirm", body), take_out(&staff, &path));
    let (said, taken) = if confirmed_first {
        in_this_order(&w, cal, confirm, take).await
    } else {
        let (taken, said) = in_this_order(&w, cal, take, confirm).await;
        (said, taken)
    };
    assert_eq!((said.status.as_u16(), taken.status.as_u16()), (200, 200), "{} {}", said.body, taken.body);
    assert_eq!(said.body["confirmed"].as_i64(), Some(i64::from(confirmed_first)), "{}", said.body);
    assert_eq!(held(&w, cal).await, []);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_confirmed_and_then_taken_out_is_over(pool: PgPool) {
    a_right_taken_out_while_it_is_confirmed(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_taken_out_and_then_confirmed_is_over(pool: PgPool) {
    a_right_taken_out_while_it_is_confirmed(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_that_becomes_more_waits_until_somebody_confirms_it_again(pool: PgPool) {
    let w = World::new(pool).await;
    let me = browser(&w, &w.staff().await);
    bring(&w, &me, &[("people", THREE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view pay_for,2020-01-01,2040-01-01\n"))]).await;
    let sure = "SELECT count(*) FROM people.relationship WHERE confirmed";
    // As a program from before this writes them, which says nothing about who gave them.
    for (says, stays) in [
        ("rights = '{view}'", true),
        ("rights = '{view,book_for}'", false),
        ("ends_on = '2039-01-01'", true),
        ("ends_on = '2041-01-01'", false),
        ("ends_on = NULL", false),
        ("starts_on = '2021-01-01'", true),
        // That day has passed, so it holds no longer than it did.
        ("starts_on = NULL", true),
        ("starts_on = '2039-01-01'", true),
        ("starts_on = '2038-01-01'", false),
        ("starts_on = NULL", false),
        ("from_person_id = (SELECT id FROM people.person WHERE first_name = 'Cal')", false),
        ("rights = '{}'", true),
        ("rights = '{view}'", false),
    ] {
        w.run("UPDATE people.relationship SET confirmed = true").await;
        assert_eq!(w.count(sure).await, 1);
        let sql = format!("UPDATE people.relationship SET {says}, version = version + 1");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&w.app.pool).await.unwrap();
        assert_eq!(w.count(sure).await, i64::from(stays), "{says}");
    }
    // Nor does one statement give more and say that somebody confirmed it.
    w.run("UPDATE people.relationship SET confirmed = false").await;
    w.run("UPDATE people.relationship SET rights = '{view,pick_up}', confirmed = true").await;
    assert_eq!(w.count(sure).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn more_rights_from_files_of_staff_and_from_the_desk_are_confirmed(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let says = |rights: &str| format!("{TIE}R1,P1,P2,guardian,{rights},,\n");
    bring(&w, &me, &[("people", THREE), ("relationships", &says("view"))]).await;
    bring(&w, &me, &[("people", THREE), ("relationships", &says("view book_for"))]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    assert_eq!(held(&w, ada).await, [("book_for view".to_string(), true)]);
    assert_eq!(log(&w, "relationship.confirmed").await, [], "the line about the import tells of them");
    let (tie, version): (Uuid, i32) = sqlx::query_as("SELECT id, version FROM people.relationship").fetch_one(&w.app.pool).await.unwrap();
    let more = json!({ "rights": ["view", "book_for", "pick_up"] });
    let r = staff.send("PATCH", &format!("/v1/relationships/{tie}"), Some(version.into()), Some(more)).await;
    assert_eq!((r.status.as_u16(), &r.body["unconfirmed"]), (200, &json!(false)), "{}", r.body);
    // The same right under the record that is kept.
    assert_eq!(join(&staff, cal, ada).await.status, 200);
    assert_eq!(held(&w, cal).await, [("book_for pick_up view".to_string(), true)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rows_about_a_record_that_was_joined_during_the_load_reach_the_kept_one(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    bring(&w, &me, &[("people", THREE), ("contacts", MAIL)]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    let (mail, tie) = (format!("{MAIL}E3,P3,email,cal@example.com,false\n"), format!("{TIE}R1,P3,P2,guardian,view,,\n"));
    let id = check(&w, &me, &[("people", THREE), ("contacts", &mail), ("relationships", &tie)]).await;
    let (joined, _) = in_this_order(&w, cal, join(&staff, ada, cal), load(&w, &me, &id, false)).await;
    assert_eq!(joined.status, 200, "{}", joined.body);
    assert_eq!(w.count("SELECT count(*) FROM people.person_contact c JOIN people.person p ON p.id = c.person_id WHERE p.first_name = 'Cal'").await, 0);
    assert_eq!(held(&w, ada).await, [("view".to_string(), true)]);
    assert_eq!(sees(&w, "cal@example.com").await, vec!["Ben"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_came_between_the_check_and_the_load_is_confirmed_with_a_line(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let me = browser(&w, &staff);
    let mail = MAIL.to_string() + CALS;
    let tie = format!("{TIE}R1,P1,P2,guardian,view,,\n");
    let files = [("people", THREE), ("contacts", mail.as_str()), ("relationships", tie.as_str())];
    let id = check(&w, &me, &files).await;
    // A key loads the people and emails, and the right is there with nobody behind it.
    bring(&w, &key, &files[..2]).await;
    bring(&w, &me, &files[2..]).await;
    unconfirmed(&w).await;
    w.run("DELETE FROM people.email_decision").await;
    load(&w, &me, &id, false).await;
    let told = async |action: &str| log(&w, action).await.into_iter().filter(|l| l.2["with_id"] == json!(id)).map(|l| l.0).collect::<Vec<_>>();
    assert_eq!(told("relationship.confirmed").await, vec!["Ada staff", "Ben staff"]);
    assert_eq!(told("person.email_decided").await, vec!["Ada staff", "Ben staff", "Cal staff"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_are_not_given_to_or_over_a_record_that_was_joined_meanwhile(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    bring(&w, &browser(&w, &staff), &[("people", THREE)]).await;
    w.run("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES (gen_random_uuid(), 'Bo', 'Moss', '2016-05-06')").await;
    let (cal, ben, bo) = (person(&w, "Cal").await, person(&w, "Ben").await, person(&w, "Bo").await);
    let tie = json!({ "from_person_id": cal, "to_person_id": bo, "kind": "guardian", "rights": ["view"] });
    let (joined, given) = in_this_order(&w, bo, join(&staff, ben, bo), staff.post("/v1/relationships", tie)).await;
    assert_eq!((joined.status.as_u16(), given.status.as_u16(), given.body["field"].as_str()), (200, 422, Some("to_person_id")), "{}", given.body);
    assert_eq!(held(&w, cal).await, []);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_earlier_first_day_from_a_key_takes_no_right_away(pool: PgPool) {
    let w = World::new(pool).await;
    let (key, staff) = (key(&w).await, w.staff().await);
    let from = |day: &str| format!("{TIE}R1,P1,P2,guardian,view,{day},\n");
    bring(&w, &browser(&w, &staff), &[("relationships", &from("2020-01-01"))]).await;
    for day in ["2019-12-01", ""] {
        let (_, done) = bring(&w, &key, &[("relationships", &from(day))]).await;
        assert_eq!((done["waiting"].as_i64(), sees(&w, "ada@example.com").await), (Some(0), vec!["Ben".to_string()]), "{day}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_that_grow_while_two_records_become_one_wait(pool: PgPool) {
    let w = World::new(pool).await;
    two_over_ben(&w).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    // A program from before this holds the tie and nobody at its ends.
    let mut other = w.app.pool.begin().await.unwrap();
    sqlx::query("UPDATE people.relationship SET rights = '{sign_for,pick_up}' WHERE rights = '{sign_for}'").execute(&mut *other).await.unwrap();
    let ends = async {
        until_waiting(&w, 1).await;
        other.commit().await.unwrap();
    };
    let staff = w.staff().await;
    let (joined, ()) = tokio::join!(join(&staff, ada, cal), ends);
    assert_eq!(joined.status, 200, "{}", joined.body);
    assert_eq!(held(&w, ada).await, [("book_for pick_up sign_for".to_string(), false)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_that_was_joined_twice_is_not_said_to_be_taken_out(pool: PgPool) {
    let w = World::new(pool).await;
    let path = added_here(&w, "relationships", two_over_ben(&w).await).await;
    w.run("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES (gen_random_uuid(), 'Dee', 'Moss', '1980-02-03')").await;
    let (ada, cal, dee) = (person(&w, "Ada").await, person(&w, "Cal").await, person(&w, "Dee").await);
    let staff = w.staff().await;
    for (keep, gone) in [(ada, cal), (dee, ada)] {
        let version: i32 = sqlx::query_scalar("SELECT version FROM people.person WHERE id = $1").bind(gone).fetch_one(&w.app.pool).await.unwrap();
        let emails: Vec<String> = sqlx::query_scalar("SELECT unnest(people.undecided_emails($1))").bind(gone).fetch_all(&w.app.pool).await.unwrap();
        let body = json!({ "other_id": gone, "other_version": version, "reason": "The same person", "emails": emails });
        let kept: i32 = sqlx::query_scalar("SELECT version FROM people.person WHERE id = $1").bind(keep).fetch_one(&w.app.pool).await.unwrap();
        let r = staff.send("POST", &format!("/v1/people/{keep}/merge"), Some(kept.into()), Some(body)).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let taken = take_out(&staff, &path).await;
    assert_eq!(taken.status, 409, "{}", taken.body);
    assert_eq!(held(&w, dee).await, [("book_for sign_for".to_string(), true)]);
    assert_eq!(w.count("SELECT count(*) FROM platform.move_change WHERE state = 'open'").await, 1);
}

/// The id and version of the right that somebody holds.
async fn tie_of(w: &World, who: Uuid) -> (Uuid, i64) {
    let sql = "SELECT id, version::bigint FROM people.relationship WHERE from_person_id = $1 AND rights <> '{}'";
    sqlx::query_as(sql).bind(who).fetch_one(&w.app.pool).await.unwrap()
}

async fn end(w: &World, staff: &Browser, who: Uuid) -> Reply {
    let (id, version) = tie_of(w, who).await;
    staff.send("POST", &format!("/v1/relationships/{id}/end"), Some(version), None).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_said_about_a_joined_right_works_at_a_club_that_went_back(pool: PgPool) {
    let w = World::new(pool).await;
    let path = added_here(&w, "relationships", two_over_ben(&w).await).await;
    let staff = w.staff().await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    assert_eq!(join(&staff, ada, cal).await.status, 200);
    members_run(&w, "there").await;
    let taken = take_out(&staff, &path).await;
    let says = taken.body["detail"].as_str().unwrap_or_default();
    assert!(taken.status == 409 && says.contains("End that one under Household") && says.contains("choose Keep theirs here again"), "{}", taken.body);
    let ended = end(&w, &staff, ada).await;
    assert_eq!((ended.status.as_u16(), held(&w, ada).await), (200, vec![]), "{}", ended.body);
    let taken = take_out(&staff, &path).await;
    assert_eq!((taken.status.as_u16(), &taken.body["state"]), (200, &json!("theirs")), "{}", taken.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_joined_right_that_came_from_the_files_is_dealt_with_there(pool: PgPool) {
    let w = World::new(pool).await;
    let tie = two_over_ben(&w).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    w.run("DELETE FROM people.relationship WHERE rights = '{sign_for}'").await;
    let says = |rights: &str| format!("{TIE}R1,P1,P2,guardian,{rights},,\n");
    bring(&w, &me, &[("people", THREE), ("relationships", &says("sign_for view"))]).await;
    let path = added_here(&w, "relationships", tie).await;
    assert_eq!(join(&staff, ada, cal).await.status, 200);
    members_run(&w, "there").await;
    let taken = take_out(&staff, &path).await;
    let text = taken.body["detail"].as_str().unwrap_or_default();
    assert!(taken.status == 409 && text.contains("change or end it there") && text.contains("Only in Harbor"), "{}", taken.body);
    // What that system says about it counts, though it was written here since.
    bring(&w, &me, &[("people", THREE), ("relationships", &says("view"))]).await;
    assert_eq!(held(&w, ada).await, [("view".to_string(), true)]);
    let only = staff.send("PUT", &path, Some(1), Some(json!({ "state": "harbor" }))).await;
    assert_eq!((only.status.as_u16(), &only.body["state"]), (200, &json!("harbor")), "{}", only.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_given_in_harbor_can_end_at_a_club_that_another_system_runs_and_nothing_more(pool: PgPool) {
    let w = World::new(pool).await;
    let tie = two_over_ben(&w).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let (ada, ben, cal) = (person(&w, "Ada").await, person(&w, "Ben").await, person(&w, "Cal").await);
    w.run("DELETE FROM people.relationship WHERE rights = '{sign_for}'").await;
    bring(&w, &me, &[("people", THREE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    added_here(&w, "relationships", tie).await;
    members_run(&w, "there").await;
    let here = async || {
        let family = staff.get(&format!("/v1/people/{ben}/family")).await.body;
        let all = family["ties"].as_array().unwrap().iter().map(|t| (t["person_id"] == json!(cal), t["here"].as_str().unwrap_or_default().to_string()));
        all.collect::<std::collections::BTreeMap<_, _>>().into_values().collect::<Vec<_>>()
    };
    assert_eq!(here().await, ["nothing", "end"], "of the files, and given in Harbor");
    // Neither more nor less nor anything new.
    for rights in [json!(["book_for", "view"]), json!(["view"])] {
        let r = staff.send("PATCH", &format!("/v1/relationships/{tie}"), Some(1), Some(json!({ "rights": rights }))).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("run_there")), "{}", r.body);
    }
    let new = json!({ "from_person_id": cal, "to_person_id": ben, "kind": "payer", "rights": ["view"] });
    assert_eq!(staff.post("/v1/relationships", new).await.body["type"], "run_there");
    let r = end(&w, &staff, ada).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("run_there")), "{}", r.body);
    assert!(r.body["detail"].as_str().unwrap().contains("End it there, and it ends here with the next load"), "{}", r.body);
    let r = end(&w, &staff, cal).await;
    assert_eq!((r.status.as_u16(), held(&w, cal).await), (200, vec![]), "{}", r.body);
    bring(&w, &me, &[("people", THREE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,2020-01-01\n"))]).await;
    assert_eq!(here().await, Vec::<String>::new(), "it ended there and so it did here");
    // One that the files have no more can end only here.
    bring(&w, &me, &[("people", THREE), ("relationships", &format!("{TIE}R1,P1,P2,guardian,view,,\n"))]).await;
    assert_eq!(here().await, ["nothing"]);
    w.run("UPDATE platform.import_record SET gone_at = now() WHERE file = 'relationships'").await;
    assert_eq!(here().await, ["end"]);
    assert_eq!(end(&w, &staff, ada).await.status, 200);
}

const PAYS: &str = "id,plan_id,club_id,payer_person_id,state,starts_on,amount,currency\n";
const CARDS: &str = "id,payer_person_id,club_id,provider,token_ref,kind,label,is_default\n";
const OWES: &str = "id,person_id,club_id,amount,currency,as_of\n";
const PLAN: (&str, &str) = ("plans", "id,name,billing_cadence,people_covered\nL1,Family,monthly,4\n");
/// What lies on a record that was made one with another.
const ASTRAY: &str = "SELECT (SELECT count(*) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id WHERE p.merged_into IS NOT NULL)
   + (SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id WHERE p.merged_into IS NOT NULL)
   + (SELECT count(*) FROM billing.opening_balance m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id WHERE p.merged_into IS NOT NULL)";

/// What somebody has at the club: memberships, cards, and what they owe.
async fn has(w: &World, who: Uuid) -> (i64, i64, i64) {
    let sql = "SELECT (SELECT count(*) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1),
       (SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1),
       (SELECT coalesce(sum(l.amount_minor), 0)::bigint FROM billing.ledger_entry l JOIN billing.account a ON a.id = l.account_id WHERE a.person_id = $1 AND l.ledger_code = 'receivable')";
    sqlx::query_as(sql).bind(who).fetch_one(&w.app.pool).await.unwrap()
}

async fn money_loaded_while_two_records_become_one(pool: PgPool, file: (&str, &str), then: (i64, i64, i64)) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    bring(&w, &me, &[("people", THREE), PLAN]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    // Only the row itself is about one of the two, so nothing before it waits for them.
    let id = check(&w, &me, &[("people", "id,first_name,last_name,birth_date\nP2,Ben,Moss,2016-05-06\n"), PLAN, file]).await;
    let (joined, _) = in_this_order(&w, cal, join(&staff, ada, cal), load(&w, &me, &id, false)).await;
    assert_eq!(joined.status, 200, "{}", joined.body);
    assert_eq!((w.count(ASTRAY).await, has(&w, ada).await), (0, then));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_loaded_while_its_payer_is_joined_is_on_the_kept_record(pool: PgPool) {
    let rows = format!("{PAYS}M1,L1,C1,P3,active,2024-01-01,49.00,USD\n");
    money_loaded_while_two_records_become_one(pool, ("memberships", &rows), (1, 0, 0)).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_loaded_while_its_payer_is_joined_is_on_the_kept_record(pool: PgPool) {
    let rows = format!("{CARDS}T1,P3,C1,demo,tok_cal,card,Visa,true\n");
    money_loaded_while_two_records_become_one(pool, ("payment_methods", &rows), (0, 1, 0)).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_loaded_while_its_payer_is_joined_is_on_the_kept_record(pool: PgPool) {
    let rows = format!("{OWES}B1,P3,C1,12.50,USD,2024-01-31\n");
    money_loaded_while_two_records_become_one(pool, ("balances", &rows), (0, 0, 1250)).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_lies_on_a_closed_record_goes_to_the_kept_one_or_is_listed(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let pays = format!("{PAYS}M1,L1,C1,P3,active,2024-01-01,49.00,USD\nM2,L1,C1,P3,active,2024-02-01,20.00,USD\n");
    let (cards, owes) = (format!("{CARDS}T1,P3,C1,demo,tok_cal,card,Visa,true\n"), format!("{OWES}B1,P3,C1,12.50,USD,2024-01-31\n"));
    let files = [("people", THREE), PLAN, ("memberships", &pays), ("payment_methods", &cards), ("balances", &owes)];
    bring(&w, &me, &files).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    assert_eq!(join(&staff, ada, cal).await.status, 200);
    assert_eq!(has(&w, ada).await, (2, 1, 1250));
    // As a load left it that went on while the two were made one. One of the memberships was changed here since.
    sqlx::query("UPDATE billing.account SET person_id = $1 WHERE person_id = $2").bind(cal).bind(ada).execute(&w.app.pool).await.unwrap();
    w.run("UPDATE memberships.membership SET version = version + 1 WHERE starts_on = '2024-02-01'").await;
    assert_eq!(w.count(ASTRAY).await, 4);
    let (id, _) = bring(&w, &me, &files).await;
    assert_eq!((has(&w, ada).await, has(&w, cal).await), ((1, 1, 1250), (1, 0, 0)));
    let told = me.get(&format!("/v1/imports/{id}/problems")).await.body;
    let told: Vec<_> =
        told.as_array().unwrap().iter().map(|p| (p["old_id"].as_str().unwrap(), p["message"].as_str().unwrap().contains("closed record"))).collect();
    assert_eq!(told, [("M2", true)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_that_changes_after_two_records_became_one_is_owed_once(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let pays = format!("{PAYS}M1,L1,C1,P1,active,2024-01-01,49.00,USD\n");
    let owes = |amount: &str| format!("{OWES}B1,P3,C1,{amount},USD,2024-01-31\n");
    bring(&w, &me, &[("people", THREE), PLAN, ("memberships", &pays), ("balances", &owes("12.50"))]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    assert_eq!(join(&staff, ada, cal).await.status, 200);
    assert_eq!((has(&w, ada).await, has(&w, cal).await), ((1, 0, 1250), (0, 0, 0)));
    bring(&w, &me, &[("people", THREE), PLAN, ("memberships", &pays), ("balances", &owes("20.00"))]).await;
    assert_eq!((has(&w, ada).await, has(&w, cal).await), ((1, 0, 2000), (0, 0, 0)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_who_was_kept_is_not_shown_as_another_one(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let pays = |amount: &str| format!("{PAYS}M1,L1,C1,P3,active,2024-01-01,{amount},USD\n");
    bring(&w, &me, &[("people", THREE), PLAN, ("memberships", &pays("49.00"))]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    assert_eq!(join(&staff, ada, cal).await.status, 200);
    let id = check(&w, &me, &[("people", THREE), PLAN, ("memberships", &pays("59.00"))]).await;
    let seen = me.get(&format!("/v1/imports/{id}")).await.body;
    let asked: Vec<&Value> = seen["preview"].as_array().unwrap().iter().flat_map(|c| c["waiting"].as_array().unwrap()).collect();
    assert_eq!(asked.len(), 1, "{seen}");
    let differs: Vec<_> = asked[0]["differs"].as_array().unwrap().iter().map(|d| d["what"].as_str().unwrap()).collect();
    assert_eq!(differs, ["price"], "{}", asked[0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_joins_a_membership_while_two_records_become_one(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let pays = format!("{PAYS}M1,L1,C1,P1,active,2024-01-01,49.00,USD\nM2,L1,C1,P3,active,2024-01-01,49.00,USD\n");
    let covers = "id,membership_id,person_id\nMP1,M1,P1\nMP2,M2,P3\n";
    let tie = format!("{TIE}R1,P3,P2,guardian,view,,\n");
    bring(&w, &me, &[("people", THREE), PLAN, ("memberships", &pays), ("membership_people", covers), ("relationships", &tie)]).await;
    let (ada, ben, cal) = (person(&w, "Ada").await, person(&w, "Ben").await, person(&w, "Cal").await);
    let sql = "SELECT m.id, m.version::bigint FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1";
    let (id, version): (Uuid, i64) = sqlx::query_as(sql).bind(cal).fetch_one(&w.app.pool).await.unwrap();
    let body = json!({ "kind": "add_person", "person_id": ben, "reason": "Asked at the desk", "waive": true });
    let path = format!("/v1/memberships/{id}/changes");
    let (joined, added) = in_this_order(&w, ben, join(&staff, ada, cal), staff.send("POST", &path, Some(version), Some(body))).await;
    assert_eq!((joined.status.as_u16(), added.status.as_u16()), (200, 201), "{} {}", joined.body, added.body);
    assert_eq!(has(&w, ada).await.0, 2);
    assert_eq!(w.count("SELECT count(*) FROM memberships.membership_person p JOIN people.person x ON x.id = p.person_id WHERE x.first_name = 'Ben'").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_row_with_nobody_to_hold_it_against_waits(pool: PgPool) {
    let w = World::new(pool).await;
    let me = browser(&w, &w.staff().await);
    let tie = |who: &str, rights: &str| format!("{TIE}R1,{who},P2,guardian,{rights},,\n");
    bring(&w, &me, &[("people", THREE), ("relationships", &tie("P3", "view"))]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    let moves = "UPDATE people.relationship SET from_person_id = $1, version = version + 1, confirmed = false";
    sqlx::query(moves).bind(ada).execute(&w.app.pool).await.unwrap();
    kept_beside(&w, "relationships", "R1", json!({ "from_person_id": cal }), json!({ "from_person_id": ada })).await;
    // The record that the row names is refused while it is loaded, so nothing says what the files allow.
    w.run("ALTER TABLE people.person ADD CONSTRAINT no_nobody CHECK (first_name <> 'Nobody')").await;
    let people = format!("{THREE}P9,Nobody,Moss,1980-02-03\n");
    let (_, done) = bring(&w, &me, &[("people", &people), ("relationships", &tie("P9", "view book_for"))]).await;
    assert_eq!(done["waiting"].as_i64(), Some(1), "{done}");
    assert!(!rights(&w).await.contains(&"book_for".to_string()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_taken_out_while_its_payer_is_joined_is_owed_by_nobody(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let pays = format!("{PAYS}M1,L1,C1,P1,active,2024-01-01,49.00,USD\n");
    let owes = format!("{OWES}B1,P3,C1,12.50,USD,2024-01-31\n");
    bring(&w, &me, &[("people", THREE), PLAN, ("memberships", &pays), ("balances", &owes)]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    let id = sqlx::query_scalar("SELECT id FROM billing.opening_balance").fetch_one(&w.app.pool).await.unwrap();
    let path = added_here(&w, "balances", id).await;
    let (joined, taken) = in_this_order(&w, cal, join(&staff, ada, cal), take_out(&staff, &path)).await;
    assert_eq!((joined.status.as_u16(), taken.status.as_u16()), (200, 200), "{} {}", joined.body, taken.body);
    assert_eq!((has(&w, ada).await, has(&w, cal).await), ((1, 0, 0), (0, 0, 0)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_left_on_a_closed_account_is_named_until_a_person_moves_it(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let pays = format!("{PAYS}M1,L1,C1,P1,active,2024-01-01,49.00,USD\n");
    let owes = format!("{OWES}B1,P3,C1,12.50,USD,2024-01-31\n");
    let files = [("people", THREE), PLAN, ("memberships", &pays), ("balances", &owes)];
    bring(&w, &me, &files).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    assert_eq!(join(&staff, ada, cal).await.status, 200);
    // As a balance left it that was replaced on the closed account.
    w.run(
        "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor)
         SELECT gen_random_uuid(), 'a0000000-0000-7000-8000-000000000001', '2024-02-01', 'receivable', CASE s WHEN 1 THEN merged_into ELSE id END, s * 1250, 'USD', 'x', '{}'
         FROM billing.account, unnest(ARRAY[1, -1]) s WHERE merged_into IS NOT NULL",
    )
    .await;
    assert_eq!((has(&w, ada).await.2, has(&w, cal).await.2), (2500, -1250));
    let loaded = async || {
        let id = check(&w, &me, &files).await;
        assert_eq!(me.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({}))).await.status, 202);
        crate::common::program(&w.app).await.run(Job::Load(id.parse().unwrap()), None).await.unwrap();
        me.get(&format!("/v1/imports/{id}")).await.body["reconcile"].clone()
    };
    let proof = loaded().await;
    let left = &proof["left_over"][0];
    assert_eq!(
        (&proof["agrees"], &left["payer"], &left["kept_payer"], &left["owed_minor"]),
        (&json!(false), &json!("Cal Moss"), &json!("Ada Moss"), &json!(-1250)),
        "{proof}"
    );
    // Nothing moved by itself.
    assert_eq!((has(&w, ada).await.2, has(&w, cal).await.2), (2500, -1250));
    let account = |of: Uuid| sqlx::query_scalar::<_, Uuid>("SELECT id FROM billing.account WHERE person_id = $1").bind(of).fetch_one(&w.app.pool);
    let (closed, open) = (account(cal).await.unwrap(), account(ada).await.unwrap());
    let path = |id: Uuid| format!("/v1/billing/accounts/{id}/move-rest");
    let every = common::with_key(&w.app, &["billing.read", "billing.write", "billing.refund"]).await;
    let by_key = every.with("idempotency-key", A_NEW_KEY).send("POST", &path(closed), Some(json!({ "owed_minor": -1250 }))).await;
    assert_eq!(by_key.status, 403, "{}", by_key.body);
    for (id, owed) in [(open, 2500), (closed, 1250)] {
        assert_eq!(staff.post(&path(id), json!({ "owed_minor": owed })).await.status, 409);
    }
    assert_eq!(has(&w, cal).await.2, -1250);
    let moved = staff.post(&path(closed), json!({ "owed_minor": -1250 })).await;
    assert_eq!((moved.status.as_u16(), &moved.body["id"]), (200, &json!(open)), "{}", moved.body);
    assert_eq!((has(&w, ada).await.2, has(&w, cal).await.2), (1250, 0));
    assert_eq!(staff.post(&path(closed), json!({ "owed_minor": -1250 })).await.status, 409);
    assert_eq!(log(&w, "account.rest_moved").await.len(), 1);
    let proof = loaded().await;
    assert_eq!((&proof["agrees"], &proof["left_over"]), (&json!(true), &json!([])), "{proof}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_of_the_files_that_harbor_changed_too_names_its_line(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let files = |last: &str| format!("{TIE}R1,P1,P2,guardian,view,,\nR2,P3,P2,guardian,pick_up,,{last}\n");
    bring(&w, &me, &[("people", THREE), ("relationships", &files(""))]).await;
    let (ada, cal) = (person(&w, "Ada").await, person(&w, "Cal").await);
    assert_eq!(join(&staff, ada, cal).await.status, 200);
    assert_eq!(held(&w, ada).await, [("pick_up view".to_string(), true)]);
    let (tie, _) = tie_of(&w, ada).await;
    kept_beside(&w, "relationships", "R1", json!({ "rights": "view" }), json!({ "rights": "pick_up view" })).await;
    let path: String =
        sqlx::query_scalar("SELECT '/v1/moves/' || move_id || '/changes/' || id FROM platform.move_change").fetch_one(&w.app.pool).await.unwrap();
    members_run(&w, "there").await;
    bring(&w, &me, &[("people", THREE), ("relationships", &files("2020-01-01"))]).await;
    let refused = end(&w, &staff, ada).await;
    let says = refused.body["detail"].as_str().unwrap_or_default();
    assert!(refused.status == 409 && says.contains("choose Keep theirs on its line"), "{}", refused.body);
    let family = staff.get(&format!("/v1/people/{ada}/family")).await.body;
    assert_eq!((&family["ties"][0]["id"], &family["ties"][0]["here"]), (&json!(tie), &json!("settle")), "{family}");
    // And that way works.
    let settled = staff.send("PUT", &path, Some(1), Some(json!({ "state": "theirs" }))).await;
    assert_eq!(settled.status, 200, "{}", settled.body);
    bring(&w, &me, &[("people", THREE), ("relationships", &files("2020-01-01"))]).await;
    let still = "SELECT rights FROM people.relationship WHERE from_person_id = $1 AND rights <> '{}' AND ends_on IS NULL";
    let still: Vec<Vec<String>> = sqlx::query_scalar(still).bind(ada).fetch_all(&w.app.pool).await.unwrap();
    assert_eq!(still, [["view"]]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_that_was_ended_here_and_is_in_the_files_again_is_listed(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let me = browser(&w, &staff);
    let says = |last: &str| format!("{TIE}R1,P1,P2,guardian,view,,{last}\n");
    bring(&w, &me, &[("people", THREE), ("relationships", &says(""))]).await;
    let ada = person(&w, "Ada").await;
    members_run(&w, "there").await;
    let other = format!("{TIE}R2,P3,P2,guardian,view,,\n");
    bring(&w, &me, &[("people", THREE), ("relationships", &other)]).await;
    assert_eq!(end(&w, &staff, ada).await.status, 200, "the files did not have it");
    let both = format!("{}R2,P3,P2,guardian,view,,\n", says(""));
    let (id, done) = bring(&w, &me, &[("people", THREE), ("relationships", &both)]).await;
    let counted = done["counts"].as_array().unwrap().iter().find(|c| c["file"] == "relationships").unwrap();
    assert_eq!((&counted["kept"], &counted["same"]), (&json!(1), &json!(1)), "{counted}");
    let told = me.get(&format!("/v1/imports/{id}/problems")).await.body;
    assert_eq!((told.as_array().unwrap().len(), &told[0]["old_id"]), (1, &json!("R1")), "{told}");
    // Once something about it changes there, it is given here as well.
    bring(&w, &me, &[("people", THREE), ("relationships", &says("2040-01-01"))]).await;
    assert_eq!(held(&w, ada).await, [("view".to_string(), true)]);
}
