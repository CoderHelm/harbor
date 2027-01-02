//! Who has to sign what: saving, publishing, and numbers that open exactly the people they count.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, id, member, person, place, works};
use common::{Browser, Client, Reply, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const WRITES: &[&str] = &["documents.read", "documents.write"];
const PUBLISHES: &[&str] = &["documents.read", "documents.write", "content.publish", "settings.manage", "audit.read"];

async fn send(app: &harbor::app::App, who: &Client, version: i64, method: &str, path: &str, body: Value) -> Reply {
    let mut c = Client::new(app);
    c.headers.clone_from(&who.headers);
    c.with("if-match", &format!("\"{version}\"")).with("idempotency-key", &Uuid::now_v7().to_string()).send(method, path, Some(body)).await
}

fn says(document: Uuid, more: Value) -> Value {
    let mut body = json!({ "document_id": document, "signer": "member", "when": "joining", "expires_months": null, "plan_ids": [], "club_ids": [] });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    body
}

/// Saves a rule and publishes it.
async fn published(p: &Place, who: &Client, document: Uuid, more: Value) -> Value {
    let made = who.send("POST", "/v1/signature-rules", Some(says(document, more))).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let path = format!("/v1/signature-rules/{}/publish", id(&made.body));
    let live = send(&p.app, who, made.body["version"].as_i64().unwrap(), "POST", &path, json!({})).await;
    assert_eq!((live.status.as_u16(), &live.body["state"]), (200, &json!("live")), "{}", live.body);
    live.body
}

/// Asks until everybody is counted. On a slow machine the first answer may say that it still goes on.
async fn counted(who: &Client, path: &str, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let r = who.get(path).await;
        assert_eq!(r.status, 200, "{}", r.body);
        if done(&r.body) {
            return r.body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{path} is still not counted");
}

async fn one(who: &Client, rule: Uuid) -> Value {
    counted(who, &format!("/v1/signature-rules/{rule}"), |r| r["counting"] == false).await
}

fn numbers(rule: &Value) -> (i64, i64, i64) {
    assert_eq!(rule["counting"], false, "{rule}");
    let n = |name: &str| rule[name].as_i64().unwrap();
    (n("must_sign"), n("signed"), n("age_unknown"))
}

/// The names behind a number, and that there are as many as it says.
async fn names(who: &Client, rule: Uuid, which: &str) -> Vec<String> {
    let body = counted(who, &format!("/v1/signature-rules/{rule}/people?who={which}"), |r| r["total"]["exact"] == true).await;
    let names: Vec<String> = body["rows"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().into()).collect();
    assert_eq!(body["total"], json!({ "count": names.len(), "exact": true }), "{which}");
    names
}

async fn signs(p: &Place, who: Uuid, name: &str) {
    let r = p.post(&format!("/v1/people/{who}/sign-links"), json!({ "address": "https://harbor.example.com" })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let phone = Client::new(&p.app).with("x-harbor-link", r.body["url"].as_str().unwrap().split_once("/sign#").unwrap().1);
    agrees(&phone).await;
    for paper in phone.get("/v1/sign").await.body["papers"].as_array().unwrap() {
        let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": name, "agreed": true, "may_sign": true });
        let r = phone.send("POST", "/v1/sign", Some(body)).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
}

/// Somebody whose record came without a birth date.
async fn unknown_age(p: &Place, club: Uuid, first: &str) -> Uuid {
    let who = person(&p.app.pool, club, first, "1990-01-01").await;
    sqlx::query("UPDATE people.person SET birth_date = NULL WHERE id = $1").bind(who).execute(&p.app.pool).await.unwrap();
    who
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rule_counts_once_a_person_publishes_it(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let waiver = p.template("waiver", "Waiver", "I agree.", json!([])).await;
    let boss = with_person(&p.app, PUBLISHES).await;
    let program = p.by_key().await;
    let made = program.made("/v1/signature-rules", says(waiver, json!({ "when": "entry" }))).await;
    let rule = id(&made);
    assert_eq!((&made["state"], &made["document"], &made["kind"], &made["where"]), (&json!("draft"), &json!("Waiver"), &json!("document"), &Value::Null));
    assert_eq!(numbers(&one(&boss, rule).await), (2, 0, 0), "a draft says how many it would be");
    let asked = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body["decision"]["reason"].clone();
    assert_eq!(asked().await, "ok", "nobody is asked before it is published");

    let path = format!("/v1/signature-rules/{rule}");
    let by_key = program.if_match(1, "POST", &format!("{path}/publish"), json!({})).await;
    assert_eq!(by_key.status, 403, "never by a key: {}", by_key.body);
    let live = send(&p.app, &boss, 1, "POST", &format!("{path}/publish"), json!({})).await;
    assert_eq!((live.status.as_u16(), &live.body["state"], &live.body["version"]), (200, &json!("live"), &json!(2)), "{}", live.body);
    assert_eq!(asked().await, "unsigned");
    assert_eq!(send(&p.app, &boss, 2, "POST", &format!("{path}/publish"), json!({})).await.status, 409, "there is nothing to publish");

    // What was published goes on until the change is published as well.
    let change = json!({ "when": "joining", "expires_months": 12 });
    assert_eq!(send(&p.app, &boss, 1, "PATCH", &path, change.clone()).await.status, 412);
    let changed = send(&p.app, &boss, 2, "PATCH", &path, change).await;
    assert_eq!((changed.status.as_u16(), &changed.body["state"], &changed.body["when"]), (200, &json!("changed"), &json!("joining")), "{}", changed.body);
    assert_eq!(asked().await, "unsigned");
    let changed = one(&boss, rule).await;
    assert_eq!(changed["after"], json!({ "must_sign": 2, "signed": 0, "age_unknown": 0 }));
    assert_eq!(send(&p.app, &boss, 3, "PATCH", &path, json!({ "signer": "cat" })).await.status, 422);
    let back = send(&p.app, &boss, 3, "PATCH", &path, json!({ "when": "entry", "expires_months": null })).await.body;
    assert_eq!((&back["state"], &back["version"], &back["after"]), (&json!("live"), &json!(4), &Value::Null), "what is in force again is no change: {back}");
    assert_eq!(send(&p.app, &boss, 4, "PATCH", &path, json!({ "when": "joining", "expires_months": 12 })).await.status, 200);
    assert_eq!(send(&p.app, &boss, 5, "POST", &format!("{path}/publish"), json!({})).await.status, 200);
    assert_eq!(asked().await, "ok");

    let past = boss.get(&format!("{path}/history")).await.body;
    assert_eq!((&past[0]["version"], &past[1]["version"], &past[1]["changes"]), (&json!(2), &json!(1), &json!([])));
    assert_eq!(
        past[0]["changes"],
        json!([{ "name": "When it must be signed", "before": "Before the first visit", "after": "Before joining" }, { "name": "Expires after", "before": "Never", "after": "1 year" }])
    );
    // The key wrote the first wording, and a person published it.
    assert_eq!(past[1]["by"], "test");
    assert!(past[1]["approved_by"].is_string() && past[0]["approved_by"].is_null(), "{past}");
    assert!(sqlx::query("UPDATE documents.requirement_change SET said = '{}'").execute(&p.app.pool).await.is_err(), "the history is only added to");
    let logged: Vec<String> = sqlx::query_scalar("SELECT action FROM platform.audit_log WHERE subject_id = $1 ORDER BY occurred_at, id")
        .bind(rule)
        .fetch_all(&p.app.pool)
        .await
        .unwrap();
    assert_eq!(logged, ["requirement.saved", "requirement.added", "requirement.saved", "requirement.saved", "requirement.saved", "requirement.changed"]);

    let end = program.post(&format!("/v1/document-requirements/{rule}/end"), json!({})).await;
    assert_eq!(end.status, 403, "ending one is for a person too");
    assert_eq!(boss.send("POST", &format!("/v1/document-requirements/{rule}/end"), Some(json!({}))).await.status, 204);
    assert_eq!(boss.get(&path).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_may_not_publish_asks_and_nobody_approves_their_own(pool: PgPool) {
    let p = place(pool).await;
    let waiver = p.template("waiver", "Waiver", "I agree.", json!([])).await;
    let (writer, boss, other) = (with_person(&p.app, WRITES).await, with_person(&p.app, PUBLISHES).await, with_person(&p.app, PUBLISHES).await);
    let made = writer.send("POST", "/v1/signature-rules", Some(says(waiver, json!({})))).await.body;
    let path = format!("/v1/signature-rules/{}", id(&made));
    let asked = send(&p.app, &writer, 1, "POST", &format!("{path}/publish"), json!({})).await;
    assert_eq!((asked.status.as_u16(), &asked.body["state"]), (200, &json!("draft")), "{}", asked.body);
    assert!(asked.body["waits"]["by"].is_string(), "{}", asked.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.requirement").await, 0);

    let on = boss.send("PUT", "/v1/document-approval", Some(json!({ "second_person": true, "version": 1 }))).await;
    assert_eq!(on.status, 200, "{}", on.body);
    let edited = send(&p.app, &boss, 1, "PATCH", &path, json!({ "expires_months": 6 })).await;
    assert_eq!((edited.status.as_u16(), &edited.body["waits"]), (200, &Value::Null), "it is another wording now: {}", edited.body);
    assert_eq!(send(&p.app, &boss, 2, "POST", &format!("{path}/publish"), json!({})).await.status, 409, "nobody approves their own words");
    let around = boss.send("POST", "/v1/document-requirements", Some(json!({ "template_id": waiver }))).await;
    assert_eq!(around.status, 409, "nor is there a way around it: {}", around.body);
    assert_eq!(send(&p.app, &other, 2, "POST", &format!("{path}/publish"), json!({})).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_numbers_open_the_people_they_count(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let boss = with_person(&p.app, PUBLISHES).await;
    let waiver = p.template("waiver", "Waiver", "I agree.", json!([])).await;
    // Ada and Leo are at both clubs, Ben is at the other one only, and Dot has no membership that goes on.
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    member(db, p.ada, &[p.ada, p.leo], p.other_club, p.plan, "frozen").await;
    let (ben, dot) = (person(db, p.other_club, "Ben", "1980-01-01").await, person(db, p.club, "Dot", "1980-01-01").await);
    member(db, ben, &[ben], p.other_club, p.plan, "active").await;
    member(db, dot, &[dot], p.club, p.plan, "ended").await;

    let rule = id(&published(&p, &boss, waiver, json!({})).await);
    assert_eq!(numbers(&one(&boss, rule).await), (3, 0, 0), "somebody at two clubs is one person");
    assert_eq!(names(&boss, rule, "missing").await, ["Ada Moss", "Ben Moss", "Leo Moss"]);
    signs(&p, p.ada, "Ada Moss").await;
    assert_eq!(numbers(&one(&boss, rule).await), (3, 2, 0));
    assert_eq!(names(&boss, rule, "missing").await, ["Ben Moss"]);
    assert_eq!(names(&boss, rule, "must_sign").await, ["Ada Moss", "Ben Moss", "Leo Moss"]);

    // Whoever looks after one club counts that one.
    let here: Browser = works(&p, "grace", &[("documents.read", Some(vec![p.club]))]).await;
    let seen = here.get(&format!("/v1/signature-rules/{rule}")).await.body;
    assert_eq!(numbers(&seen), (2, 2, 0));
    let list = here.get("/v1/signature-rules/page").await.body;
    assert_eq!((&list["rows"][0]["must_sign"], &list["total"]["count"]), (&json!(2), &json!(1)), "{list}");
    assert_eq!(boss.get(&format!("/v1/signature-rules/page?scope=club:{}", p.other_club)).await.body["rows"][0]["must_sign"], 3);

    // A change of who signs takes nothing away from what was signed.
    let path = format!("/v1/signature-rules/{rule}");
    let version = one(&boss, rule).await["version"].as_i64().unwrap();
    let changed = send(&p.app, &boss, version, "PATCH", &path, json!({ "signer": "guardian" })).await;
    assert_eq!(changed.status, 200, "{}", changed.body);
    assert_eq!(numbers(&one(&boss, rule).await), (3, 2, 0), "not before it is published");
    assert_eq!(send(&p.app, &boss, version + 1, "POST", &format!("{path}/publish"), json!({})).await.status, 200);
    assert_eq!(numbers(&one(&boss, rule).await), (1, 1, 0), "Leo is the only child, and Ada has signed for him");

    // A signature that runs out is missing from that day on.
    sqlx::query("UPDATE documents.requirement SET renew_months = 1").execute(db).await.unwrap();
    sqlx::query("SELECT documents.count_again(ARRAY[$1], NULL)").bind(p.leo).execute(db).await.unwrap();
    let again: Option<chrono::NaiveDate> = sqlx::query_scalar("SELECT again_on FROM documents.signing WHERE id = $1").bind(p.leo).fetch_one(db).await.unwrap();
    let month = sqlx::query_scalar::<_, chrono::NaiveDate>("SELECT (platform.today(NULL) + interval '1 month')::date").fetch_one(db).await.unwrap();
    assert_eq!(again, Some(month));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_stopped_because_their_age_is_not_known(pool: PgPool) {
    let p = place(pool).await;
    let boss = with_person(&p.app, PUBLISHES).await;
    let waiver = p.template("waiver", "Waiver for juniors", "I agree.", json!([])).await;
    let rose = unknown_age(&p, p.club, "Rose").await;
    member(&p.app.pool, rose, &[rose], p.club, p.plan, "active").await;
    member(&p.app.pool, p.ada, &[p.leo], p.club, p.plan, "active").await;
    let rule = id(&published(&p, &boss, waiver, json!({ "signer": "guardian", "when": "entry" })).await);

    assert_eq!(numbers(&one(&boss, rule).await), (1, 0, 1), "they stand on their own");
    assert_eq!(names(&boss, rule, "missing").await, ["Leo Moss"]);
    assert_eq!(names(&boss, rule, "age_unknown").await, ["Rose Moss"]);
    let card = p.staff.get(&format!("/v1/desk/people/{rose}?club_id={}", p.club)).await.body;
    assert_eq!(card["decision"]["reason"], "ok", "{card}");
    let todos: Vec<&str> = card["todos"].as_array().unwrap().iter().map(|t| t["text"].as_str().unwrap()).collect();
    assert_eq!(todos, ["Ask for the birth date."]);
    let list = p.staff.get(&format!("/v1/documents/unsigned?club_id={}", p.club)).await.body;
    assert_eq!((&list["count"], &list["people"][0]["name"]), (&json!(1), &json!("Leo Moss")));

    sqlx::query("UPDATE people.person SET birth_date = '1990-05-05' WHERE id = $1").bind(rose).execute(&p.app.pool).await.unwrap();
    assert_eq!(numbers(&one(&boss, rule).await), (1, 0, 0));
    sqlx::query("UPDATE people.person SET birth_date = current_date - 3000 WHERE id = $1").bind(rose).execute(&p.app.pool).await.unwrap();
    assert_eq!(numbers(&one(&boss, rule).await), (2, 0, 0));
    assert_eq!(p.staff.get(&format!("/v1/desk/people/{rose}?club_id={}", p.club)).await.body["decision"]["reason"], "unsigned");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rule_of_another_club_is_not_there(pool: PgPool) {
    let p = place(pool).await;
    let boss = with_person(&p.app, PUBLISHES).await;
    let waiver = p.template("waiver", "Waiver", "I agree.", json!([])).await;
    let (north, south) = (p.club, p.other_club);
    let theirs = id(&published(&p, &boss, waiver, json!({ "club_ids": [south] })).await);
    let both = published(&p, &boss, waiver, json!({ "club_ids": [south, north] })).await;
    assert_eq!(both["where"], "Tidewater North and Tidewater South");
    let here =
        works(&p, "grace", &[("documents.read", Some(vec![north])), ("documents.write", Some(vec![north])), ("content.publish", Some(vec![north]))]).await;
    for path in ["", "/history", "/people"] {
        assert_eq!(here.get(&format!("/v1/signature-rules/{theirs}{path}")).await.status, 404, "{path}");
    }
    let list = here.get("/v1/signature-rules/page").await.body;
    assert_eq!(list["rows"].as_array().unwrap().iter().map(id).collect::<Vec<_>>(), [id(&both)]);
    assert_eq!(list["rows"][0]["where"], "2 clubs", "the other club is not named");
    let change = here.send("PATCH", &format!("/v1/signature-rules/{}", id(&both)), Some(2), Some(json!({ "expires_months": 1 }))).await;
    assert_eq!(change.status, 403, "it is about a club that is not theirs as well: {}", change.body);
    assert_eq!(here.post("/v1/signature-rules", says(waiver, json!({ "club_ids": [south] }))).await.status, 403);
    assert_eq!(here.post("/v1/signature-rules", says(waiver, json!({ "club_ids": [north] }))).await.status, 201);

    // The older list has room for one club, and never shows only the first of several.
    let old = p.staff.get("/v1/document-requirements").await.body;
    assert_eq!(old.as_array().unwrap().iter().map(id).collect::<Vec<_>>(), [theirs]);
    let texts = p.staff.get("/v1/find/texts?search=waiv").await.body;
    assert_eq!((&texts["rows"][0]["name"], &texts["rows"][0]["detail"]), (&json!("Waiver"), &json!("Version 1")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_list_is_searched_sorted_and_filtered(pool: PgPool) {
    let p = place(pool).await;
    let boss = with_person(&p.app, PUBLISHES).await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let (waiver, form) = (p.template("waiver", "Waiver", "I agree.", json!([])).await, p.template("form", "Pool rules", "I shower first.", json!([])).await);
    let first = id(&published(&p, &boss, waiver, json!({ "plan_ids": [p.plan] })).await);
    let second = id(&published(&p, &boss, form, json!({ "signer": "guardian", "when": "booking" })).await);
    let third = id(&p.made("/v1/signature-rules", says(form, json!({ "club_ids": [p.other_club] }))).await);
    boss.get(&format!("/v1/signature-rules/{first}")).await;
    let found = async |query: &str| {
        let r = boss.get(&format!("/v1/signature-rules/page?{query}")).await;
        assert_eq!(r.status, 200, "{query}: {}", r.body);
        r.body["rows"].as_array().unwrap().iter().map(id).collect::<Vec<_>>()
    };
    assert_eq!(found("sort=-must_sign").await, [first, second, third]);
    assert_eq!(found("where=kind:any:form&where=state:any:live").await, [second]);
    assert_eq!(found("where=must_sign:over:1").await, [first]);
    assert_eq!(found("where=when:any:booking").await, [second]);
    assert_eq!(found("search=south").await, [third]);
    assert_eq!(found("search=waiver").await, [first]);
    let marks = boss.get("/v1/signature-rules/marks?sort=document").await;
    assert_eq!(marks.status, 200, "{}", marks.body);
    assert_eq!(boss.get("/v1/signature-rules/page?where=color:any:red").await.status, 422);
}

/// While an update runs, the release before still adds rules for one club and reads them by its own columns.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_release_before_still_writes_and_reads_the_rules(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let waiver = p.template("waiver", "Waiver", "I agree.", json!([])).await;
    let boss = with_person(&p.app, PUBLISHES).await;
    let old = Uuid::now_v7();
    sqlx::query("INSERT INTO documents.requirement (id, template_id, club_id, plan_id, signer, stops_entry) VALUES ($1, $2, $3, $4, 'self', true)")
        .bind(old)
        .bind(waiver)
        .bind(p.club)
        .bind(p.plan)
        .execute(&p.app.pool)
        .await
        .unwrap();
    let rule = one(&boss, old).await;
    assert_eq!(
        (&rule["state"], &rule["when"], &rule["club_ids"], &rule["plan_ids"]),
        (&json!("live"), &json!("entry"), &json!([p.club]), &json!([p.plan])),
        "{rule}"
    );
    assert_eq!(boss.get(&format!("/v1/signature-rules/{old}/history")).await.body.as_array().unwrap().len(), 1);

    let new = id(&published(&p, &boss, waiver, json!({ "when": "entry", "club_ids": [p.club], "plan_ids": [p.plan] })).await);
    let read = async || -> (Option<Uuid>, Option<Uuid>, bool) {
        sqlx::query_as("SELECT club_id, plan_id, stops_entry FROM documents.requirement WHERE id = $1").bind(new).fetch_one(&p.app.pool).await.unwrap()
    };
    assert_eq!(read().await, (Some(p.club), Some(p.plan), true));
    let changed = send(&p.app, &boss, 2, "PATCH", &format!("/v1/signature-rules/{new}"), json!({ "when": "joining", "club_ids": [], "plan_ids": [] })).await;
    assert_eq!(changed.status, 200, "{}", changed.body);
    assert_eq!(send(&p.app, &boss, 3, "POST", &format!("/v1/signature-rules/{new}/publish"), json!({})).await.status, 200);
    assert_eq!(read().await, (None, None, false));
}
