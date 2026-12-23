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
    let me = Client::new(&w.app).with("cookie", &format!("harbor={}", staff.token())).with("x-harbor-request", "1").with("idempotency-key", A_NEW_KEY);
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
    assert_eq!(ben[0].1, "Ben Moss was born on 2001-05-06, not on 2016-05-06.");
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
