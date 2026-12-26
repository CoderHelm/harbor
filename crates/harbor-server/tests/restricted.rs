//! What a program reads never says who a person is whose data is restricted. Their rows stay, with ids and amounts.
#![allow(clippy::unwrap_used)]

mod common;
#[allow(dead_code)]
mod routes;

use std::collections::BTreeSet;

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use common::filled::{ADA, BEN, CLUB, filled, named};
use common::{Browser, Reply, with_key};
use harbor::app::App;
use harbor::auth;
use routes::NOBODY;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// The table a part of an address stands for.
const TABLES: &[(&str, &str)] = &[
    ("accounts", "billing.account"),
    ("attachments", "documents.attachment"),
    ("breaches", "privacy.breach"),
    ("clubs", "platform.club"),
    ("companies", "people.company"),
    ("content", "catalog.item"),
    ("document-templates", "documents.template"),
    ("documents", "documents.document"),
    ("exports", "platform.export"),
    ("images", "catalog.image"),
    ("imports", "platform.import_batch"),
    ("instructors", "bookings.instructor"),
    ("invoices", "billing.invoice"),
    ("membership-changes", "memberships.membership_change"),
    ("memberships", "memberships.membership"),
    ("message-adapters", "messages.adapter"),
    ("moves", "platform.move"),
    ("payments", "billing.payment"),
    ("payouts", "billing.payout"),
    ("people", "people.person"),
    ("price-increases", "memberships.price_increase"),
    ("privacy-requests", "privacy.request"),
    ("programs", "bookings.offering"),
    ("provider-tests", "billing.provider_ask"),
    ("published", "catalog.item"),
    ("releases", "catalog.release"),
    ("runs", "billing.run"),
    ("sales", "desk.sale"),
    ("sessions", "bookings.session"),
    ("setups", "billing.method_setup"),
    ("staff", "platform.staff_user"),
    ("stock", "desk.item"),
    ("turns", "platform.move_turn"),
    ("webhook-deliveries", "platform.webhook_delivery"),
    ("webhooks", "platform.webhook_endpoint"),
];
/// What is not the id of a row.
const WORDS: &[(&str, &str)] =
    &[("feeds", CLUB), ("message-kinds", "bill.issued"), ("periods", "visits"), ("{id}", "320"), ("copies", NOBODY), ("unsubscribe", "none")];

/// A row of the restricted person when there is one, and the shared one otherwise.
async fn row(app: &App, table: &str) -> String {
    let sql = format!("SELECT id::text FROM {table} WHERE id IN (filled.key($1, $2), filled.key($1, $3)) ORDER BY id = filled.key($1, $2) DESC LIMIT 1");
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(table).bind(ADA).bind(CLUB).fetch_optional(&app.pool).await.unwrap();
    found.unwrap_or_else(|| panic!("{table} has no row"))
}

/// Every address that is read, with the rows of the restricted person in it, and the ways to ask it for them.
async fn addresses(app: &App) -> Vec<(String, Vec<String>)> {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let table = routes::all();
    let id = async |table: &str| row(app, table).await;
    let (club, person) = (id("platform.club").await, id("people.person").await);
    let (activity, session) = (id("bookings.activity").await, id("bookings.session").await);
    let mut all = Vec::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        let Some(about) = methods.get("get") else { continue };
        let name = about["operationId"].as_str().unwrap().to_string();
        let (mut filled, mut before) = (Vec::new(), "");
        for part in path.split('/') {
            filled.push(if !part.starts_with('{') {
                part.to_string()
            } else if part == "{other}" {
                sqlx::query_scalar::<_, String>("SELECT filled.key('people.person', $1)::text").bind(BEN).fetch_one(&app.pool).await.unwrap()
            } else if let Some((_, word)) = WORDS.iter().find(|w| w.0 == before) {
                word.to_string()
            } else {
                let known = TABLES.iter().find(|t| t.0 == before).unwrap_or_else(|| panic!("say in TABLES which rows {path} is about"));
                id(known.1).await
            });
            before = part;
        }
        let takes: BTreeSet<&str> =
            about["parameters"].as_array().into_iter().flatten().filter(|p| p["in"] == "query").filter_map(|p| p["name"].as_str()).collect();
        let sent = table.iter().find(|r| r.0 == name).and_then(|r| r.2.as_str()).unwrap_or_default();
        let mut asked: Vec<(String, String)> = url::form_urlencoded::parse(sent.as_bytes()).into_owned().collect();
        for (field, value) in [("club_id", &club), ("activity_id", &activity), ("session_id", &session)] {
            if takes.contains(field) {
                asked.retain(|a| a.0 != field);
                asked.push((field.into(), value.clone()));
            }
        }
        for (field, value) in [("from", "2030-01-01"), ("to", "2030-01-07"), ("text", "zephyrwood"), ("months", "12")] {
            if takes.contains(field) && !asked.iter().any(|a| a.0 == field) {
                asked.push((field.into(), value.into()));
            }
        }
        let path = filled.join("/");
        let with = |more: &[(&str, &str)]| {
            let mut to = url::form_urlencoded::Serializer::new(String::new());
            to.extend_pairs(asked.iter().filter(|a| !more.iter().any(|m| m.0 == a.0))).extend_pairs(more);
            format!("{path}?{}", to.finish())
        };
        let mut ways = vec![with(&[])];
        if takes.contains("person_id") {
            ways.push(with(&[("person_id", &person)]));
        }
        if takes.contains("search") {
            ways.push(with(&[("search", "zephyrwood")]));
        }
        // A short page has a place to go on from, and that place can have a name in it.
        if takes.contains("limit") {
            ways.push(with(&[("limit", "1")]));
        }
        if takes.contains("sort") {
            ways.push(with(&[("limit", "1"), ("sort", "name")]));
        }
        all.push((name, ways));
    }
    all
}

/// All of an answer in small letters, with what is packed into the places of a list.
fn unpacked(answer: &Reply) -> String {
    fn look(v: &Value, out: &mut String) {
        match v {
            Value::Array(list) => list.iter().for_each(|v| look(v, out)),
            Value::Object(map) => map.values().for_each(|v| look(v, out)),
            Value::String(text) => {
                if let Ok(bytes) = BASE64_URL_SAFE_NO_PAD.decode(text) {
                    out.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
            _ => {}
        }
    }
    let mut out = String::from_utf8_lossy(&answer.bytes).into_owned();
    look(&answer.body, &mut out);
    out.to_lowercase()
}

/// The ids and the amounts in an answer.
fn ids_and_amounts(answer: &Value, out: &mut BTreeSet<String>) {
    match answer {
        Value::Array(list) => list.iter().for_each(|v| ids_and_amounts(v, out)),
        Value::Object(map) => {
            for (key, v) in map {
                match v {
                    Value::Number(n) if key.ends_with("_minor") => out.extend([format!("{key} {n}")]),
                    Value::String(id) if Uuid::parse_str(id).is_ok() => out.extend([format!("{key} {id}")]),
                    v => ids_and_amounts(v, out),
                }
            }
        }
        _ => {}
    }
}

/// Ada is restricted and Ben is not. A key that may do everything, and somebody who signed in and may too.
async fn town(pool: PgPool) -> (App, common::Client, Browser) {
    let app = common::app(pool);
    let staff = Browser::staff(&app, "robin@example.com", &[("Administrator", None)]).await;
    let [ada, _] = filled(&app).await;
    named(&app, ADA, "Quillona", "Zephyrwood").await;
    named(&app, BEN, "Bertolt", "Underhay").await;
    sqlx::query("DELETE FROM privacy.limit_on").execute(&app.pool).await.unwrap();
    sqlx::query("INSERT INTO privacy.limit_on (id, person_id, what, why, made_by) VALUES (gen_random_uuid(), $1, 'use', 'Says the birth date is wrong', '{}')")
        .bind(ada)
        .execute(&app.pool)
        .await
        .unwrap();
    let key = with_key(&app, auth::PERMISSIONS).await;
    (app, key, staff)
}

/// Goes through every address there is, so a new list is looked at without a line here.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_key_reads_who_a_restricted_person_is(pool: PgPool) {
    let (app, key, staff) = town(pool).await;
    let (mut told, mut shown, mut others) = (Vec::new(), BTreeSet::new(), BTreeSet::new());
    for (name, ways) in addresses(&app).await {
        for path in ways {
            let read = key.get(&path).await;
            assert!(read.status.as_u16() < 500, "{path}: {}", read.body);
            let seen = unpacked(&read);
            // The words that were asked for may come back as the question.
            let found: Vec<&str> = ["quillona", "zephyrwood", "quilly"].into_iter().filter(|w| seen.contains(w)).collect();
            if !found.is_empty() {
                told.push(format!("{path} says {found:?}"));
            }
            if seen.contains("underhay") {
                others.insert(name.clone());
            }
            if unpacked(&staff.get(&path).await).contains("zephyrwood") {
                shown.insert(name.clone());
            }
        }
    }
    assert!(told.is_empty(), "a key gets to know a person whose data is restricted:\n{}", told.join("\n"));
    // The walk does reach the lists with names in them, and only hers is taken out.
    for name in ["pageInvoices", "pageSales", "pageEntries", "pageUpcomingChanges", "readScheduledSession", "readInvoice", "readSale", "readMembership"] {
        assert!(shown.contains(name), "{name} shows staff nobody. These do: {shown:?}");
    }
    for name in ["pageInvoices", "pageSales", "pageEntries"] {
        assert!(others.contains(name), "{name} has to show a key everybody else. These do: {others:?}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_rows_of_a_restricted_person_stay(pool: PgPool) {
    let (app, key, staff) = town(pool).await;
    let session = row(&app, "bookings.session").await;
    let lists = ["/v1/invoices/page", "/v1/desk/sales/page", "/v1/desk/entries/page", "/v1/membership-changes/page"].map(String::from);
    for path in lists.into_iter().chain([format!("/v1/schedule/sessions/{session}")]) {
        let (read, seen) = (key.get(&path).await, staff.get(&path).await);
        assert_eq!((read.status.as_u16(), seen.status.as_u16()), (200, 200), "{path}: {}", read.body);
        let (mut by_key, mut by_staff) = (BTreeSet::new(), BTreeSet::new());
        ids_and_amounts(&read.body, &mut by_key);
        ids_and_amounts(&seen.body, &mut by_staff);
        assert!(!by_staff.is_empty(), "{path} is empty");
        assert_eq!(by_key, by_staff, "{path}");
        assert!(read.body.to_string().contains("Restricted"), "{path}: {}", read.body);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_list_in_the_order_of_names_goes_on_past_them(pool: PgPool) {
    let (_, key, staff) = town(pool).await;
    let walk = async |by_key: bool| {
        let (mut ids, mut after) = (Vec::new(), None::<String>);
        for _ in 0..20 {
            let more = after.as_ref().map(|a| format!("&after={a}")).unwrap_or_default();
            let path = format!("/v1/membership-changes/page?sort=name&limit=1{more}");
            let page = if by_key { key.get(&path).await } else { staff.get(&path).await };
            assert_eq!(page.status, 200, "{path}: {}", page.body);
            ids.extend(page.body["rows"].as_array().unwrap().iter().map(|r| r["id"].to_string()));
            after = page.body["next"].as_str().map(String::from);
            if after.is_none() {
                break;
            }
        }
        ids
    };
    let all = walk(false).await;
    assert_eq!(all.len(), 2, "one of each");
    assert_eq!(walk(true).await, all);
}

/// What cannot be looked through is not given out at all.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn their_papers_and_files_with_everybody_take_a_person(pool: PgPool) {
    let (app, key, staff) = town(pool).await;
    let person = row(&app, "people.person").await;
    for path in [
        format!("/v1/documents/{}/file", row(&app, "documents.document").await),
        format!("/v1/attachments/{}/file", row(&app, "documents.attachment").await),
        format!("/v1/people/{person}/photo"),
    ] {
        assert_eq!(key.get(&path).await.status, 404, "{path}");
    }
    sqlx::query("DELETE FROM platform.export_person").execute(&app.pool).await.unwrap();
    let export = format!("/v1/exports/{}/file", row(&app, "platform.export").await);
    let refused = key.get(&export).await;
    assert_eq!((refused.status.as_u16(), &refused.body["type"]), (403, &Value::from("restricted")), "{}", refused.body);
    assert_eq!(staff.get(&export).await.status, 200);
    sqlx::query("DELETE FROM privacy.limit_on").execute(&app.pool).await.unwrap();
    assert_eq!(key.get(&export).await.status, 200, "nobody is restricted any more");
}
