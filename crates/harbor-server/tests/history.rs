//! Who did what: asked, filtered, sealed, forgotten, and seen only by whoever may see it.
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
    let there = at.with_timezone(&chrono_tz::Asia::Tokyo);
    let there = (there.format("%Y-%m-%d at %H:%M").to_string(), there.date_naive());
    let said = h.admin.get("/v1/audit-log/ask?q=who+gave+Priya+access&time_zone=Asia/Tokyo").await.body;
    assert!(said["answer"].as_str().unwrap().ends_with(&there.0), "{said}");
    let on = async |day: chrono::NaiveDate| {
        h.admin.get(&format!("/v1/audit-log?subject_id={priya}&subject_type=staff_user&from={day}&to={day}&time_zone=Asia/Tokyo")).await.body
    };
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_role_says_who_gave_it(pool: PgPool) {
    let h = house(pool).await;
    let (desk, manager) = (role(&h.app, "Front desk").await, role(&h.app, "Club manager").await);
    let priya = h.invite("Priya Shah", "priya@example.com", &desk).await;
    let find = async || {
        let all = h.admin.get("/v1/staff").await.body;
        let list = all["staff"].as_array().or(all.as_array()).unwrap().clone();
        list.into_iter().find(|s| s["id"] == json!(priya)).unwrap()
    };
    let first = find().await["roles"][0].clone();
    assert_eq!(first["given_by"], "grace", "{first}");

    let both = json!({ "roles": [{ "role_id": desk, "clubs": [h.north] }, { "role_id": manager, "clubs": [h.south] }] });
    let version = find().await["version"].as_i64();
    let second = Browser::staff(&h.app, "omar@example.com", &[("Administrator", None)]).await;
    let r = second.send("PATCH", &format!("/v1/staff/{priya}"), version, Some(both)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let told: Vec<Value> =
        sqlx::query_scalar("SELECT jsonb_build_object('actor', actor, 'data', data) FROM platform.outbox_event WHERE type = 'access.changed' ORDER BY id")
            .fetch_all(&h.app.pool)
            .await
            .unwrap();
    assert_eq!(told.last().unwrap()["data"], json!({ "action": "staff.roles_given" }));
    assert!(!format!("{told:?}").contains("omar"), "an event carries no name");
    // The role that was there already still says who gave it, and when.
    let now = find().await["roles"].clone();
    let of = |id: &str| now.as_array().unwrap().iter().find(|r| r["role_id"] == json!(id)).unwrap().clone();
    assert_eq!((of(&desk)["given_by"].clone(), of(&manager)["given_by"].clone()), (json!("grace"), json!("omar")), "{now}");
    assert_eq!(of(&desk)["given_at"], first["given_at"]);

    let history = h.admin.get(&format!("/v1/audit-log?subject_type=staff_user&subject_id={priya}")).await.body;
    let last = &entries(&history)[0];
    assert_eq!((last["by"].clone(), last["action"].clone()), (json!("omar"), json!("staff.roles_given")));
    assert!(last["title"].as_str().unwrap().contains("Club manager") && last["title"].as_str().unwrap().contains("Tidewater South"), "{last}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_event_carries_the_ids_of_the_actor_and_nothing_else(pool: PgPool) {
    let h = house(pool).await;
    let id = |n: u128| Uuid::from_u128(n).to_string();
    let actors = [
        (json!({ "kind": "staff", "id": id(1), "name": "Noor Haddad", "from": "Safari on a Mac" }), json!({ "kind": "staff", "id": id(1) })),
        (
            json!({ "kind": "key", "id": id(2), "name": "Kiosk", "email": "new@example.com", "made_by": { "id": id(1), "name": "Noor Haddad", "phone": "555 0100" } }),
            json!({ "kind": "key", "id": id(2), "made_by": { "id": id(1) } }),
        ),
        (json!({ "kind": "key", "id": id(2), "name": "Kiosk", "made_by": null }), json!({ "kind": "key", "id": id(2) })),
        (json!({ "kind": "person", "id": id(3), "name": "Wren Holt", "app": { "name": "Club app" } }), json!({ "kind": "person", "id": id(3) })),
        (json!({ "kind": "harbor", "name": "Harbor" }), json!({ "kind": "harbor" })),
        (
            json!({ "kind": "clock", "name": "Harbor", "started_by": { "kind": "staff", "id": id(1), "name": "Noor Haddad" } }),
            json!({ "kind": "clock", "started_by": { "kind": "staff", "id": id(1) } }),
        ),
    ];
    let told = async || -> Vec<Value> {
        sqlx::query_scalar("SELECT actor FROM platform.outbox_event WHERE type = 'test.told' ORDER BY sequence").fetch_all(&h.app.pool).await.unwrap()
    };
    let wanted: Vec<Value> = actors.iter().map(|a| a.1.clone()).collect();
    let mut db = h.app.pool.acquire().await.unwrap();
    for (n, (actor, _)) in actors.iter().enumerate() {
        harbor::change::event(&mut db, actor, "test.told", ("club", h.north), n as i32, json!({})).await.unwrap();
    }
    assert_eq!(told().await, wanted);

    // The migration does the same to what was written before it, sent or not.
    for (n, (actor, _)) in actors.iter().enumerate() {
        sqlx::query(
            "UPDATE platform.outbox_event SET actor = $1, published_at = CASE WHEN $2 % 2 = 0 THEN now() END WHERE type = 'test.told' AND sequence = $2",
        )
        .bind(actor)
        .bind(n as i32)
        .execute(&mut *db)
        .await
        .unwrap();
    }
    assert_ne!(told().await, wanted);
    let migration = include_str!("../migrations/0024_who_did_it.sql");
    let clean = migration.lines().find(|l| l.starts_with("UPDATE platform.outbox_event")).unwrap();
    sqlx::raw_sql(clean).execute(&mut *db).await.unwrap();
    assert_eq!(told().await, wanted);
}

/// A key that a person made, used for a real change.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_name_of_whoever_made_a_key_stays_in_the_log(pool: PgPool) {
    let h = house(pool).await;
    let made = h.admin.post("/v1/keys", json!({ "name": "Front door kiosk", "permissions": ["people.write"], "clubs": null })).await;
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
async fn staff_see_the_history_of_what_they_may_see(pool: PgPool) {
    let h = house(pool).await;
    // One club: only what belongs to it, and nothing about who works at the other.
    let list = h.manager.get("/v1/audit-log?limit=200").await;
    assert_eq!(list.status, 200, "{}", list.body);
    assert!(!entries(&list.body).is_empty() && entries(&list.body).iter().all(|e| e["club_id"] == json!(h.north)), "{}", list.body);
    assert_eq!(h.manager.get(&format!("/v1/audit-log?person_id={}", h.sage)).await.status, 404);

    // Without the right to see activity, the history of a member and nothing about access.
    let names = ["people.read"];
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Greeter', $1)").bind(&names[..]).execute(&h.app.pool).await.unwrap();
    let greeter = Browser::staff(&h.app, "ines@example.com", &[("Greeter", None)]).await;
    let me: Uuid = sqlx::query_scalar("SELECT id FROM platform.staff_user WHERE email = 'ines@example.com'").fetch_one(&h.app.pool).await.unwrap();
    assert_eq!(greeter.get("/v1/audit-log").await.status, 403);
    assert_eq!(greeter.get("/v1/audit-log/ask?q=who").await.status, 403);
    assert_eq!(greeter.get(&format!("/v1/audit-log?subject_type=staff_user&subject_id={me}")).await.status, 403);
    // A name for the kind that opens it does not open the lines about access behind the id.
    let sly = greeter.get(&format!("/v1/audit-log?subject_type=person&subject_id={me}")).await;
    assert!(sly.status == 403 || entries(&sly.body).is_empty(), "{}", sly.body);
    let theirs = greeter.get(&format!("/v1/audit-log?person_id={}", h.wren)).await;
    assert_eq!((theirs.status.as_u16(), titles(&theirs.body)), (200, vec!["Added Wren Holt"]), "{}", theirs.body);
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
async fn a_look_is_written_once_an_hour_and_the_file_holds_what_the_filters_show(pool: PgPool) {
    let h = house(pool).await;
    let find = format!("person_id={}&what=person", h.wren);
    let shown = h.admin.get(&format!("/v1/audit-log?{find}")).await.body;
    let ids: Vec<String> = entries(&shown).iter().map(|e| e["id"].as_str().unwrap().into()).collect();
    assert!(!ids.is_empty(), "{shown}");
    for _ in 0..3 {
        let file = h.admin.get(&format!("/v1/audit-log.csv?{find}")).await;
        assert_eq!(file.status, 200);
        let mut lines = csv::Reader::from_reader(&file.bytes[..]);
        let at = lines.headers().unwrap().iter().position(|n| n == "id").unwrap();
        let there: Vec<String> = lines.records().map(|r| r.unwrap()[at].to_string()).collect();
        assert_eq!(there, ids);
    }
    let looks: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'history.downloaded'").fetch_one(&h.app.pool).await.unwrap();
    assert_eq!(looks, 1);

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

/// The seals of the log cover the line and not its columns, nor what is kept beside it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_columns_repeat_the_line_and_what_is_beside_it_is_proven_by_it(pool: PgPool) {
    let h = house(pool).await;
    let desk = role(&h.app, "Front desk").await;
    h.invite("Priya Shah", "priya@example.com", &desk).await;
    let path = format!("/v1/people/{}", h.wren);
    assert_eq!(h.admin.send("PATCH", &path, Some(1), Some(json!({ "last_name": "Holt Reed" }))).await.status, 200);

    // Every column that was added has its place here, so that a new one cannot be forgotten.
    let made_again = [
        ("club_id", "coalesce(after->>'club_id', CASE WHEN subject_type = 'club' THEN subject_id::text END)"),
        ("actor_kind", "actor->>'kind'"),
        ("actor_id", "CASE WHEN actor->>'id' ~ '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$' THEN actor->>'id' END"),
        ("with_id", "after->>'with_id'"),
        ("part_of", "after->>'part_of'"),
        ("stands_for", "CASE WHEN after ? 'part_of' THEN after->>'count' END"),
        ("amount_minor", "coalesce(after->>'amount_minor', after->>'price_minor', after->>'total_minor')"),
    ];
    let first = ["id", "occurred_at", "actor", "action", "subject_type", "subject_id", "person_id", "before", "after"];
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT column_name::text FROM information_schema.columns WHERE table_schema = 'platform' AND table_name = 'audit_log'")
            .fetch_all(&h.app.pool)
            .await
            .unwrap();
    for c in columns.iter().filter(|c| !first.contains(&c.as_str())) {
        let (name, from) = made_again.iter().find(|m| m.0 == c).unwrap_or_else(|| panic!("{c} says something the line does not"));
        let sql = format!("SELECT count(*) FROM platform.audit_log WHERE {name}::text IS DISTINCT FROM {from}");
        let differ: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(&h.app.pool).await.unwrap();
        assert_eq!(differ, 0, "{name}");
    }

    let count = async |sql: &'static str| sqlx::query_scalar::<_, i64>(sql).fetch_one(&h.app.pool).await.unwrap();
    assert!(count("SELECT count(*) FROM platform.audit_private").await >= 3);
    let wrong = "SELECT count(*) FROM platform.audit_private p JOIN platform.audit_log a ON a.id = p.line_id WHERE a.after->>'print' IS DISTINCT FROM platform.print_of(p.salt, p.before, p.after)";
    assert_eq!(count(wrong).await, 0);
    assert_eq!(count("SELECT count(*) FROM platform.audit_log WHERE concat(before, after) ~ 'Holt|Wren|1991'").await, 0);
    for sql in ["UPDATE platform.audit_private SET salt = 'x'", "DELETE FROM platform.audit_private", "DELETE FROM platform.audit_log"] {
        assert!(sqlx::query(sql).execute(&h.app.pool).await.unwrap_err().to_string().contains("only added to"), "{sql}");
    }

    // An erased person leaves the line, without what it said about them.
    let gone: i64 = sqlx::query_scalar("SELECT platform.forget_in_log($1)").bind(h.wren.parse::<Uuid>().unwrap()).fetch_one(&h.app.pool).await.unwrap();
    assert!(gone >= 2);
    let left = h.admin.get(&format!("/v1/audit-log?person_id={}", h.wren)).await.body;
    assert!(entries(&left).len() >= 2 && !left.to_string().contains("1991-02-03") && !left.to_string().contains("Holt Reed\",\"first"), "{left}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_without_a_line_is_shown_in_settings(pool: PgPool) {
    let h = house(pool).await;
    assert_eq!(h.admin.get("/v1/audit-log/gaps").await.body, json!([]));
    let actor = json!({ "kind": "staff", "id": Uuid::now_v7(), "name": "Grace Lin" });
    let mut tx = h.app.pool.begin().await.unwrap();
    harbor::history::gap(&mut tx, &actor, "POST /v1/somewhere").await.unwrap();
    tx.commit().await.unwrap();
    let gaps = h.admin.get("/v1/audit-log/gaps").await.body;
    assert_eq!((gaps[0]["route"].clone(), gaps[0]["times"].clone()), (json!("POST /v1/somewhere"), json!(1)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_came_from_the_former_system_never_looks_like_staff(pool: PgPool) {
    let app = app(pool);
    let files = common::folder(&[("notes", "id,person_id,body,author,written_at\nN1,P1,Prefers mornings,Sam,2020-01-02T10:00:00Z\n")]);
    harbor::imports::run_folder(&app, &files, "old", false, &json!({ "kind": "staff", "id": Uuid::now_v7(), "name": "Grace Lin" })).await.unwrap();
    let admin = Browser::staff(&app, "grace@example.com", &[]).await;
    let page = admin.get("/v1/audit-log?limit=200").await.body;
    // The move itself is what somebody here did. What it brought is not listed as theirs.
    let by_staff: Vec<&Value> = entries(&page).iter().filter(|e| e["actor"]["name"] == "Grace Lin").collect();
    assert!(!by_staff.is_empty() && by_staff.iter().all(|e| e["subject_type"] == "import"), "{page}");
    let person: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ada'").fetch_one(&app.pool).await.unwrap();
    let theirs = Client::new(&app).with("cookie", &format!("harbor={}", admin.token())).get(&format!("/v1/audit-log?person_id={person}")).await.body;
    assert!(entries(&theirs).iter().all(|e| e["by"] != "Grace Lin"), "{theirs}");
}
