//! Who did what: asked, filtered, downloaded, and seen only by those who can see it.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Browser, Client, app, with_key};
use harbor::app::App;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Two clubs, a member at each, an administrator, and a manager at the first club.
struct House {
    app: App,
    admin: Browser,
    manager: Browser,
    north: Uuid,
    south: Uuid,
    wren: String,
    sage: String,
}

async fn house(pool: PgPool) -> House {
    let app = app(pool);
    let admin = Browser::staff(&app, "grace@example.com", &[]).await;
    let (north, south) = (Uuid::now_v7(), Uuid::now_v7());
    for (id, name) in [(north, "Tidewater North"), (south, "Tidewater South")] {
        sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, $2, 'America/New_York', 'USD', 'US')")
            .bind(id)
            .bind(name)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let add = async |first: &str, last: &str, club: Uuid| {
        let made = admin.post("/v1/people", json!({ "first_name": first, "last_name": last, "birth_date": "1991-02-03", "home_club_id": club })).await;
        assert_eq!(made.status, 201, "{}", made.body);
        made.body["id"].as_str().unwrap().to_string()
    };
    let (wren, sage) = (add("Wren", "Holt", north).await, add("Sage", "Moss", south).await);
    let manager = Browser::staff(&app, "noor@example.com", &[("Club manager", Some(vec![north]))]).await;
    House { app, admin, manager, north, south, wren, sage }
}

async fn role(app: &App, name: &str) -> String {
    sqlx::query_scalar("SELECT id::text FROM platform.role WHERE name = $1").bind(name).fetch_one(&app.pool).await.unwrap()
}

fn entries(page: &Value) -> &Vec<Value> {
    page["entries"].as_array().unwrap_or_else(|| panic!("no entries in {page}"))
}

fn titles(page: &Value) -> Vec<&str> {
    entries(page).iter().map(|e| e["title"].as_str().unwrap()).collect()
}

impl House {
    async fn ask(&self, question: &str) -> Value {
        let coded: String = url::form_urlencoded::byte_serialize(question.as_bytes()).collect();
        let r = self.admin.get(&format!("/v1/audit-log/ask?q={coded}")).await;
        assert_eq!(r.status, 200, "{question}: {}", r.body);
        r.body
    }

    async fn invite(&self, name: &str, email: &str, role: &str) -> String {
        let body = json!({ "name": name, "email": email, "way": "link", "roles": [{ "role_id": role, "clubs": [self.north] }] });
        let made = self.admin.post("/v1/staff", body).await;
        assert!(made.status.is_success(), "{}", made.body);
        made.body["id"].as_str().unwrap().into()
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn questions_are_answered_with_a_name_and_a_time(pool: PgPool) {
    let h = house(pool).await;
    let desk = role(&h.app, "Front desk").await;
    let priya = h.invite("Priya Shah", "priya@example.com", &desk).await;

    let said = h.ask("who gave Priya access").await;
    assert!(said["answer"].as_str().unwrap().starts_with("grace"), "{said}");
    assert_eq!((said["missed"].clone(), entries(&said["page"])[0]["subject_id"].clone()), (json!([]), json!(priya)));
    assert_eq!(titles(&said["page"]), ["Invited Priya Shah"]);

    // One clock for the answer and its days, when one is asked for.
    let at: chrono::DateTime<chrono::Utc> = serde_json::from_value(entries(&said["page"])[0]["occurred_at"].clone()).unwrap();
    let tokyo: harbor_core::zone::Zone = "Asia/Tokyo".parse().unwrap();
    let there = at.with_timezone(&tokyo).naive_local();
    let there = (there.format("%Y-%m-%d %H:%M").to_string(), there.date());
    let said = h.admin.get("/v1/audit-log/ask?q=who+gave+Priya+access&time_zone=Asia/Tokyo").await.body;
    assert!(said["answer"].as_str().unwrap().ends_with(&there.0), "{said}");
    let on = async |day: chrono::NaiveDate| h.admin.get(&format!("/v1/audit-log?subject_id={priya}&from={day}&to={day}&time_zone=Asia/Tokyo")).await.body;
    assert_eq!(titles(&on(there.1).await), ["Invited Priya Shah"]);
    assert!(entries(&on(there.1.pred_opt().unwrap()).await).is_empty());
    assert_eq!(h.admin.get("/v1/audit-log?from=2030-01-01&time_zone=Tidewater").await.status, 422);

    // What was not understood is named, and the rest still counts.
    let said = h.ask("what did grace do today with zebras").await;
    assert!(said["missed"].to_string().contains("zebras"), "{said}");
    assert!(entries(&said["page"]).iter().all(|e| e["by"] == "grace"), "{said}");

    // Two people of one name are asked about, and nothing is answered for either.
    let other = json!({ "first_name": "Wren", "last_name": "Holt", "home_club_id": h.south });
    assert_eq!(h.admin.post("/v1/people", other).await.status, 201);
    let said = h.ask("who changed Wren Holt").await;
    assert_eq!((said["answer"].clone(), said["unsure"][0]["choices"].as_array().unwrap().len()), (Value::Null, 2), "{said}");
}

/// What is said about each choice of the first name that fits several, in order.
fn told_apart(said: &Value) -> Vec<String> {
    let mut all: Vec<String> = said["unsure"][0]["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| ["label", "about", "also"].iter().filter_map(|k| c[k].as_str()).collect::<Vec<_>>().join(", "))
        .collect();
    all.sort();
    all
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_of_one_name_are_told_apart_by_what_the_caller_may_see(pool: PgPool) {
    let h = house(pool).await;
    let desk = role(&h.app, "Front desk").await;
    for (name, email) in [("Jo Ek", "jo@example.com"), ("Jo Ek", "jo.ek@example.com"), ("Jo Sand", "sand@example.com")] {
        h.invite(name, email, &desk).await;
    }
    for (last, number, club) in [("Ek", "P-7", h.north), ("Ek", "P-8", h.north), ("Lund", "P-9", h.south)] {
        let person = json!({ "first_name": "Jo", "last_name": last, "home_club_id": club });
        let made = h.admin.post("/v1/people", person).await;
        sqlx::query("INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES ($1, $2::text::uuid, 'card', $3)")
            .bind(Uuid::now_v7())
            .bind(made.body["id"].as_str().unwrap())
            .bind(number)
            .execute(&h.app.pool)
            .await
            .unwrap();
    }
    let all = [
        "Jo Ek, Front desk at Tidewater North, jo.ek@example.com",
        "Jo Ek, Front desk at Tidewater North, jo@example.com",
        "Jo Ek, Member at Tidewater North, Number P-7",
        "Jo Ek, Member at Tidewater North, Number P-8",
        "Jo Lund, Member at Tidewater South",
        "Jo Sand, Front desk at Tidewater North",
    ];
    assert_eq!(told_apart(&h.ask("who changed Jo").await), all);

    // Without the right to look after staff, nobody reads a role or an email here.
    let finance = Browser::staff(&h.app, "fin@example.com", &[("Finance", None)]).await;
    let said = finance.get("/v1/audit-log/ask?q=who+changed+Jo").await.body;
    assert_eq!(told_apart(&said)[..2], ["Jo Ek, Member at Tidewater North, Number P-7", "Jo Ek, Member at Tidewater North, Number P-8"]);
    assert!(told_apart(&said).iter().filter(|t| !t.contains("Member")).all(|t| t.ends_with(", Staff")) && !said["unsure"].to_string().contains('@'), "{said}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_changes_at_once_are_one_line_that_opens(pool: PgPool) {
    let h = house(pool).await;
    let part = Uuid::now_v7();
    let write = async |action: &str, person: Option<&str>, after: Value| {
        sqlx::query(
            "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id, after) VALUES ($1, $2, $3, 'papers_before', $4, $5::uuid, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(json!({ "kind": "staff", "id": Uuid::from_u128(7), "name": "Grace Lin" }))
        .bind(action)
        .bind(part)
        .bind(person)
        .bind(after)
        .execute(&h.app.pool)
        .await
        .unwrap();
    };
    for person in [&h.wren, &h.sage] {
        write("document.recorded", Some(person), json!({ "title": "Waiver", "part_of": part })).await;
    }
    write("documents.recorded", None, json!({ "count": 2, "signed_in": "the old system", "part_of": part })).await;

    let list = h.admin.get("/v1/audit-log?what=document").await.body;
    assert_eq!((titles(&list), &entries(&list)[0]["count"]), (vec!["Recorded 2 documents signed earlier"], &json!(2)), "{list}");
    let inside = h.admin.get(&format!("/v1/audit-log?part_of={}", entries(&list)[0]["part_of"].as_str().unwrap())).await.body;
    assert_eq!(titles(&inside), ["Recorded a document Sage Moss signed earlier", "Recorded a document Wren Holt signed earlier"]);
    // On the page of one of them, and for someone who cannot see the line for all, each stands by itself.
    let hers = h.admin.get(&format!("/v1/audit-log?what=document&person_id={}", h.wren)).await.body;
    assert_eq!(titles(&hers), ["Recorded a document Wren Holt signed earlier"]);
    let north = h.manager.get("/v1/audit-log?what=document").await.body;
    assert_eq!(titles(&north), ["Recorded a document Wren Holt signed earlier"]);
}

/// A key that a person made, used for a real change.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_name_of_whoever_made_a_key_stays_in_the_log(pool: PgPool) {
    let h = house(pool).await;
    let until = chrono::Utc::now() + chrono::Duration::days(30);
    let asked = json!({ "name": "Front door kiosk", "permissions": ["people.write"], "clubs": null, "expires_at": until });
    let made = h.admin.post("/v1/keys", asked).await;
    assert!(made.status.is_success(), "{}", made.body);
    let key = Client::new(&h.app).with("x-api-key", made.body["key"].as_str().unwrap());
    let r = key.send("POST", "/v1/people", Some(json!({ "first_name": "Ada", "last_name": "Moss", "home_club_id": h.north }))).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let actor = |table: &str, at: &str| format!("SELECT actor FROM platform.{table} WHERE actor->>'kind' = 'key' ORDER BY {at} DESC LIMIT 1");
    let line: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(actor("audit_log", "occurred_at"))).fetch_one(&h.app.pool).await.unwrap();
    let event: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(actor("outbox_event", "id"))).fetch_one(&h.app.pool).await.unwrap();
    assert_eq!(line["made_by"]["name"], "grace");
    assert_eq!(event, json!({ "kind": "key", "id": line["id"], "made_by": { "id": line["made_by"]["id"] } }));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_sees_more_by_asking(pool: PgPool) {
    let h = house(pool).await;
    let desk = role(&h.app, "Front desk").await;
    h.invite("Priya Shah", "priya@example.com", &desk).await;
    // One club: what was done to people there, and nothing about access or the other club, whichever way it is asked.
    let asked = format!("/v1/audit-log?person_id={}", h.sage);
    for path in [
        "/v1/audit-log?limit=200",
        "/v1/audit-log?what=access",
        &format!("/v1/audit-log?club_id={}", h.south),
        &asked,
        "/v1/audit-log/ask?q=who+added+Sage+Moss",
    ] {
        let r = h.manager.get(path).await;
        let list = if r.body["page"].is_object() { &r.body["page"] } else { &r.body };
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert!(entries(list).iter().all(|e| e["person_id"] == json!(h.wren)), "{path}: {}", r.body);
        assert!(!list.to_string().contains("Sage"), "{path}: {}", r.body);
    }
    let choices = h.manager.get("/v1/audit-log/filters").await.body;
    assert!(!choices.to_string().contains("Priya") && choices["clubs"].as_array().unwrap().len() == 1, "{choices}");
    assert!(choices["by"].to_string().contains("grace"), "{choices}");

    // Without the right to see activity there is nothing to ask, also about a member or a drawer.
    let front = Browser::staff(&h.app, "ines@example.com", &[("Front desk", None)]).await;
    for path in [
        "/v1/audit-log",
        "/v1/audit-log/ask?q=who",
        "/v1/audit-log/filters",
        "/v1/audit-log/gaps",
        "/v1/audit-log.csv",
        &format!("/v1/audit-log?person_id={}", h.wren),
    ] {
        assert_eq!(front.get(path).await.status, 403, "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_refused_is_one_line_with_a_count(pool: PgPool) {
    let h = house(pool).await;
    let key = with_key(&h.app, &["people.read"]).await;
    for _ in 0..5 {
        assert_eq!(key.send("POST", "/v1/people", Some(json!({ "first_name": "X", "last_name": "Y" }))).await.status, 403);
    }
    assert_eq!(key.send("GET", "/v1/keys", None).await.status, 403);
    // Reading what is not sensitive leaves nothing.
    assert_eq!(key.get("/v1/billing/debts").await.status, 403);
    let page = h.admin.get("/v1/audit-log?what=refused").await.body;
    let mut lines: Vec<(&str, Value)> = entries(&page).iter().map(|e| (e["after"]["operation"].as_str().unwrap(), e["times"].clone())).collect();
    lines.sort_unstable_by_key(|l| l.0);
    assert_eq!(lines, [("addPerson", json!(5)), ("listKeys", Value::Null)], "{page}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_file_holds_what_the_filters_show_and_says_who_took_it(pool: PgPool) {
    let h = house(pool).await;
    let find = format!("person_id={}&what=person", h.wren);
    let shown = h.admin.get(&format!("/v1/audit-log?{find}")).await.body;
    let ids: Vec<String> = entries(&shown).iter().map(|e| e["id"].as_str().unwrap().into()).collect();
    assert!(!ids.is_empty(), "{shown}");
    for _ in 0..2 {
        let file = h.admin.get(&format!("/v1/audit-log.csv?{find}")).await;
        assert_eq!(file.status, 200);
        let mut lines = csv::Reader::from_reader(&file.bytes[..]);
        let at = lines.headers().unwrap().iter().position(|n| n == "id").unwrap();
        let there: Vec<String> = lines.records().map(|r| r.unwrap()[at].to_string()).collect();
        assert_eq!(there, ids);
    }
    let looks: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'history.downloaded'").fetch_one(&h.app.pool).await.unwrap();
    assert_eq!(looks, 2);

    // Page by page is the same list as all at once.
    let all = h.admin.get("/v1/audit-log?limit=200").await.body;
    let (mut next, mut seen) = (String::new(), Vec::new());
    loop {
        let page = h.admin.get(&format!("/v1/audit-log?limit=2{next}")).await.body;
        seen.extend(entries(&page).clone());
        let Some(after) = page["next"].as_str() else { break };
        next = format!("&after={after}");
    }
    assert_eq!(&seen, entries(&all));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn lines_that_were_there_before_still_read(pool: PgPool) {
    let h = house(pool).await;
    // As an older version wrote them: another word for an action, and nothing that says which club.
    for (action, subject, after) in [("kiosk.painted", Uuid::now_v7(), Value::Null), ("club.changed", h.south, json!({ "name": "Tidewater South" }))] {
        sqlx::query("INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, after) VALUES ($1, $2, $3, 'club', $4, $5)")
            .bind(Uuid::now_v7())
            .bind(json!({ "kind": "staff", "name": "Grace Lin" }))
            .bind(action)
            .bind(subject)
            .bind(after)
            .execute(&h.app.pool)
            .await
            .unwrap();
    }
    let page = h.admin.get("/v1/audit-log?limit=2").await.body;
    assert_eq!(titles(&page), ["Changed the club Tidewater South", "Kiosk painted"]);
    assert_eq!(entries(&page)[0]["club"], "Tidewater South");
    let there = h.admin.get(&format!("/v1/audit-log?club_id={}&what=setting", h.south)).await.body;
    assert_eq!(titles(&there), ["Changed the club Tidewater South"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_makes_the_indexes_and_mends_an_unfinished_one(pool: PgPool) {
    let good = "SELECT array_agg(c.relname::text ORDER BY c.relname) FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid
      WHERE i.indrelid = 'platform.audit_log'::regclass AND i.indisvalid AND c.relname = ANY('{audit_log_action,audit_log_actor,audit_log_club_time,audit_log_part,audit_log_subject}')";
    let all = ["audit_log_action", "audit_log_actor", "audit_log_club_time", "audit_log_part", "audit_log_subject"].map(String::from).to_vec();
    harbor::db::update(&harbor::db::MIGRATIONS, &pool).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, Option<Vec<String>>>(good).fetch_one(&pool).await.unwrap(), Some(all.clone()));
    sqlx::query("UPDATE pg_index SET indisvalid = false WHERE indexrelid = 'platform.audit_log_part'::regclass").execute(&pool).await.unwrap();
    harbor::db::update(&harbor::db::MIGRATIONS, &pool).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, Option<Vec<String>>>(good).fetch_one(&pool).await.unwrap(), Some(all));
}
