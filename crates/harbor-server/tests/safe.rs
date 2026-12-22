//! What a club can promise about signed papers: who signed, that nothing was changed since, how long they are kept,
//! and that a person gets everything about them.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, email, id, member, person, place};
use common::{Client, Reply};
use harbor::app::Job;
use harbor::seal;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn waiver(p: &Place, questions: Value) -> Uuid {
    let t = p.template("waiver", "Waiver", "I, {{signer}}, agree for {{full_name}}.", questions).await;
    p.made("/v1/document-requirements", json!({ "template_id": t, "stops_entry": true })).await;
    t
}

async fn rule(p: &Place, more: Value) -> Reply {
    let mut body = p.staff.get(&format!("/v1/document-rules?club_id={}", p.club)).await.body;
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    p.staff.send("PUT", "/v1/document-rules", Some(body)).await
}

async fn ask(p: &Place, who: Uuid) -> Reply {
    p.post(&format!("/v1/people/{who}/sign-links"), json!({ "address": "https://harbor.example.com", "club_id": p.club })).await
}

async fn opened(p: &Place, who: Uuid) -> Client {
    let r = ask(p, who).await;
    assert_eq!(r.status, 201, "{}", r.body);
    Client::new(&p.app).with("x-harbor-link", r.body["url"].as_str().unwrap().split_once('#').unwrap().1)
}

async fn signs(phone: &Client, name: &str, answers: Value) -> Reply {
    agrees(phone).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": name, "agreed": true, "may_sign": true, "answers": answers });
    phone.send("POST", "/v1/sign", Some(body)).await
}

async fn papers(p: &Place, who: Uuid) -> Value {
    p.staff.get(&format!("/v1/people/{who}/papers?club_id={}", p.club)).await.body
}

/// The six digits in the newest message.
async fn code(p: &Place) -> String {
    p.app.run(Job::Send, None).await.unwrap();
    let id: Uuid = p.one("SELECT id FROM messages.message WHERE kind = 'sign_code' ORDER BY id DESC LIMIT 1").await;
    let kept: Value = serde_json::from_slice(&p.app.files.get(&format!("outbox/{id}.json")).await.unwrap().unwrap()).unwrap();
    let text = kept["email"]["text"].as_str().unwrap();
    let words: Vec<&str> = text.split_whitespace().collect();
    let digits = |w: &str| w.len() == 3 && w.chars().all(|c| c.is_ascii_digit());
    words.windows(2).find(|w| digits(w[0]) && digits(w[1])).unwrap_or_else(|| panic!("no code in {text}")).concat()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_forwarded_link_is_worth_nothing_without_the_code(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p, json!([])).await;
    assert_eq!(rule(&p, json!({ "asks_code": true })).await.status, 409, "a club that sends nothing cannot send a code");
    p.sends().await;
    assert_eq!(rule(&p, json!({ "asks_code": true })).await.status, 200);
    let phone = opened(&p, p.ada).await;
    let page = phone.get("/v1/sign").await.body;
    assert_eq!((&page["asks_code"], &page["signer"], &page["papers"], &page["club"]), (&json!(true), &json!(""), &json!([]), &json!("Tidewater North")));
    assert_eq!(phone.send("POST", "/v1/sign/electronic", Some(json!({ "agreed": true, "text": "x" }))).await.body["type"], "code_needed");
    let check = |code: String| phone.send("POST", "/v1/sign/code/check", Some(json!({ "code": code })));
    assert_eq!(check("123456".into()).await.status, 422, "no code was sent yet");

    let sent = phone.send("POST", "/v1/sign/code", None).await;
    assert_eq!((sent.status.as_u16(), &sent.body["code_sent_to"]), (200, &json!("ad...@example.com")));
    let first = code(&p).await;
    let wrong = format!("{:06}", (first.parse::<u32>().unwrap() + 1) % 1_000_000);
    for _ in 0..5 {
        assert_eq!(check(wrong.clone()).await.status, 422);
    }
    assert_eq!(check(first).await.status, 422, "after five tries the right one is too late");
    phone.send("POST", "/v1/sign/code", None).await;
    let second = code(&p).await;
    let pass = check(format!("{} {}", &second[..3], &second[3..])).await;
    assert_eq!(pass.status, 200, "{}", pass.body);
    assert_eq!(check(second).await.status, 422, "a code works once");

    // Only the browser that typed it in gets any further.
    assert_eq!(phone.get("/v1/sign").await.body["papers"], json!([]));
    let mut mine = Client::new(&p.app);
    mine.headers.clone_from(&phone.headers);
    let mine = mine.with("x-harbor-pass", pass.body["pass"].as_str().unwrap());
    assert_eq!(signs(&mine, "Ada Moss", json!({})).await.status, 200);
    let doc = papers(&p, p.ada).await["documents"][0].clone();
    assert_eq!(doc["proven_by"], "ada@example.com");
    assert_eq!(phone.get(&format!("/v1/sign/copies/{}", id(&doc))).await.status, 401);
    // What was sent is not left lying about for staff to read.
    assert!(p.one::<bool>("SELECT bool_and(body = 'The code is not shown.' AND html IS NULL) FROM messages.message WHERE kind = 'sign_code'").await);
    // Codes are not sent without end.
    let phone = opened(&p, p.leo).await;
    let mut said = Vec::new();
    for _ in 0..6 {
        said.push(phone.send("POST", "/v1/sign/code", None).await.status.as_u16());
    }
    assert_eq!(said, [200, 200, 200, 200, 200, 429]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn links_cannot_be_guessed(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p, json!([])).await;
    let phone = opened(&p, p.ada).await;
    let mut last = 0;
    for n in 0..21 {
        last = Client::new(&p.app).with("x-harbor-link", &format!("guess {n}")).get("/v1/sign").await.status.as_u16();
    }
    assert_eq!((last, phone.get("/v1/sign").await.status.as_u16()), (429, 200), "and nobody with a real link is shut out by it");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_links_at_once_make_one_paper(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p, json!([])).await;
    let (a, b) = (opened(&p, p.ada).await, opened(&p, p.ada).await);
    agrees(&a).await;
    agrees(&b).await;
    let (x, y) = tokio::join!(signs(&a, "Ada Moss", json!({})), signs(&b, "Ada Moss", json!({})));
    assert_eq!((x.status.as_u16(), y.status.as_u16()), (200, 200), "{} {}", x.body, y.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 1);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.link_item WHERE document_id IS NULL").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_guardian_is_proven_can_be_doubted_and_ends_at_eighteen(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    waiver(&p, json!([])).await;
    assert_eq!(rule(&p, json!({ "needs_proof": true })).await.status, 200);
    let r = ask(&p, p.leo).await;
    assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("proof")));
    let tie = papers(&p, p.leo).await["signers"][0].clone();
    assert_eq!(tie["proof"], Value::Null);
    let path = format!("/v1/relationships/{}/proof", tie["relationship_id"].as_str().unwrap());
    assert_eq!(p.staff.send("PUT", &path, Some(json!({ "how": " " }))).await.status, 422);
    assert_eq!(p.staff.send("PUT", &path, Some(json!({ "how": "Birth certificate seen at the desk" }))).await.status, 200);
    let phone = opened(&p, p.leo).await;
    // The proof is looked at once more when they sign.
    sqlx::query("DELETE FROM documents.right_proof").execute(db).await.unwrap();
    assert_eq!(signs(&phone, "Ada Moss", json!({})).await.status, 409);
    assert_eq!(p.staff.send("PUT", &path, Some(json!({ "how": "Birth certificate seen at the desk" }))).await.status, 200);
    assert_eq!(signs(&phone, "Ada Moss", json!({})).await.status, 200);
    assert_eq!(papers(&p, p.leo).await["needed"], json!([]));

    // Another guardian does not agree. The paper stays, and no longer counts.
    let doc = id(&papers(&p, p.leo).await["documents"][0]);
    let back = format!("/v1/documents/{doc}/take-back");
    assert_eq!(p.post(&back, json!({ "why": "" })).await.status, 422);
    assert_eq!(p.post(&back, json!({ "why": "The other parent does not agree" })).await.status, 204);
    assert_eq!(p.post(&back, json!({ "why": "Again" })).await.status, 409);
    let now = papers(&p, p.leo).await;
    assert_eq!((&now["needed"][0]["why"], &now["documents"][0]["taken_back_why"]), (&json!("taken_back"), &json!("The other parent does not agree")));
    assert_eq!(signs(&opened(&p, p.leo).await, "Ada Moss", json!({})).await.status, 200);
    assert_eq!(papers(&p, p.leo).await["needed"], json!([]));

    // On the 18th birthday the guardian's signature stops counting, and they sign for themselves.
    sqlx::query("UPDATE people.person SET birth_date = (current_date - interval '18 years')::date WHERE id = $1").bind(p.leo).execute(db).await.unwrap();
    assert_eq!(papers(&p, p.leo).await["needed"][0]["why"], "grown_up");
    assert_eq!(signs(&opened(&p, p.leo).await, "Leo Moss", json!({})).await.status, 200);
    assert_eq!(papers(&p, p.leo).await["needed"], json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_from_the_system_before_count_and_the_rest_are_asked_for(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let t = waiver(&p, json!([])).await;
    let desk = async |who: Uuid| p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await.body["decision"]["reason"].clone();
    assert_eq!(desk(p.ada).await, "unsigned");
    // A club that has just moved in is reminded and shuts nobody out.
    assert_eq!(rule(&p, json!({ "lets_in_until": chrono::Utc::now().date_naive() + chrono::Duration::days(30) })).await.status, 200);
    assert_eq!((desk(p.ada).await, papers(&p, p.ada).await["needed"][0]["why"].clone()), (json!("ok"), json!("never")));

    let row = |who: Uuid, day: &str| json!({ "person_id": who, "template_id": t, "signed_on": day, "signed_name": "Ada Moss" });
    let all = json!({ "club_id": p.club, "papers": [row(p.ada, "2024-03-05"), row(Uuid::now_v7(), "2024-03-05"), row(p.ada, "2999-01-01"),
        { "system": "before", "old_id": "M1", "template_id": t, "signed_on": "2024-03-05", "signed_name": "Ada Moss" }] });
    let r = p.post("/v1/documents/signed-before", all.clone()).await;
    assert_eq!((r.status.as_u16(), &r.body["written"], r.body["problems"].as_array().unwrap().len()), (200, &json!(1), 3));
    let r = p.post("/v1/documents/signed-before", all).await;
    assert_eq!((&r.body["written"], &r.body["known"]), (&json!(0), &json!(1)));
    let now = papers(&p, p.ada).await;
    let doc = &now["documents"][0];
    assert_eq!(
        (&now["needed"], &doc["signed_through"], &doc["recorded_by"], &doc["file_sha256"]),
        (&json!([]), &json!("before"), &json!("test"), &Value::Null)
    );
    assert!(doc["created_at"].as_str().unwrap().starts_with("2024-03-05"));
    assert_eq!(p.staff.get(&format!("/v1/documents/{}/file", id(doc))).await.status, 404, "there is no file to show");
    assert_eq!(papers(&p, p.leo).await["needed"][0]["why"], "never", "who is missing one is still asked");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_are_kept_as_long_as_they_must_be_and_no_longer(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let t = waiver(&p, json!([{ "key": "asthma", "label": "Anything about breathing?", "type": "text", "health": true }])).await;
    assert_eq!(signs(&opened(&p, p.ada).await, "Ada Moss", json!({ "asthma": "An inhaler" })).await.status, 200);
    p.post(
        "/v1/documents/signed-before",
        json!({ "papers": [{ "person_id": p.ada, "template_id": t, "signed_on": "2001-03-05", "signed_name": "Ada Moss" }] }),
    )
    .await;
    let key: String = p.one("SELECT object_key FROM documents.document WHERE object_key IS NOT NULL").await;
    let count = async || p.one::<i64>("SELECT count(*) FROM documents.document").await;

    // Nothing goes by itself while nobody asked for it.
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 2);
    // A hold keeps even what is past its time.
    let hold = format!("/v1/people/{}/hold", p.ada);
    p.made(&hold, json!({ "why": "A claim about a fall" })).await;
    let forget = format!("/v1/people/{}/papers/forget", p.ada);
    let r = p.post(&forget, json!({})).await;
    assert_eq!((r.status.as_u16(), &r.body["goes"], r.body["stays"].as_array().unwrap().len()), (202, &json!(0), 2));
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 2);
    assert!(sqlx::query("DELETE FROM documents.document").execute(db).await.is_err());
    assert_eq!(p.post(&format!("{hold}/end"), json!({})).await.status, 204);
    let r = p.post(&forget, json!({})).await;
    assert_eq!((&r.body["goes"], r.body["stays"][0]["until"].is_string()), (&json!(1), true));
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 1, "the old one went, and the new one stays its seven years");
    assert!(p.app.files.get(&key).await.unwrap().is_some());

    // Years later the rest goes by itself, with its file.
    for sql in [
        "ALTER TABLE documents.document DISABLE TRIGGER USER",
        "UPDATE documents.document SET created_at = now() - interval '7 years 1 day', good_until = NULL",
        "ALTER TABLE documents.document ENABLE TRIGGER USER",
    ] {
        sqlx::query(sql).execute(db).await.unwrap();
    }
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!((count().await, p.app.files.get(&key).await.unwrap().is_none(), p.one::<i64>("SELECT count(*) FROM documents.answer").await), (0, true, 0));
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.forget_request").await, 0);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'document.cleared'").await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_changed_audit_log_is_noticed(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let add = async |hours: i32| {
        sqlx::query("INSERT INTO platform.audit_log (id, occurred_at, actor, action, subject_type, subject_id) SELECT gen_random_uuid(), now() - make_interval(hours => $1), '{\"name\": \"Test\"}', 'thing.done', 'thing', gen_random_uuid() FROM generate_series(1, 3)")
            .bind(hours)
            .execute(db)
            .await
            .unwrap();
    };
    add(5).await;
    seal::run(&p.app).await.unwrap();
    seal::run(&p.app).await.unwrap();
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_seal").await, 1, "nothing new, no new seal");
    assert!(seal::check_all(&p.app).await.unwrap().is_empty());
    let off = async |sql: &'static str| {
        for sql in ["ALTER TABLE platform.audit_log DISABLE TRIGGER USER", sql, "ALTER TABLE platform.audit_log ENABLE TRIGGER USER"] {
            sqlx::query(sql).execute(db).await.unwrap();
        }
    };
    let bad = async || seal::check_all(&p.app).await.unwrap().len();
    off("UPDATE platform.audit_log SET action = 'thing.undone' WHERE id = (SELECT id FROM platform.audit_log WHERE action = 'thing.done' ORDER BY id LIMIT 1)")
        .await;
    assert_eq!(bad().await, 1);
    off("UPDATE platform.audit_log SET action = 'thing.done' WHERE action = 'thing.undone'").await;
    assert_eq!(bad().await, 0);
    off("DELETE FROM platform.audit_log WHERE id = (SELECT id FROM platform.audit_log WHERE action = 'thing.done' ORDER BY id LIMIT 1)").await;
    assert_eq!(bad().await, 1);
    // Making the seal anew in the database does not help: its copy in the storage is another one.
    sqlx::query("UPDATE platform.audit_seal s SET (rows_total, seal) = (SELECT rows_total, seal FROM platform.audit_print(s.since, s.until, ''))")
        .execute(db)
        .await
        .unwrap();
    assert_eq!(bad().await, 1);
    let r = p.staff.get("/v1/audit/seals").await.body;
    assert_eq!((r["seals"].as_i64(), r["broken"].as_array().unwrap().len()), (Some(1), 1));
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.outbox_event WHERE type = 'audit.broken'").await, 1, "told once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_gets_everything_and_private_files_stay_private(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    waiver(&p, json!([{ "key": "asthma", "label": "Anything about breathing?", "type": "text", "health": true }])).await;
    assert_eq!(signs(&opened(&p, p.ada).await, "Ada Moss", json!({ "asthma": "An inhaler" })).await.status, 200);
    let stranger = person(db, p.club, "Zoltan", "1990-01-01").await;
    email(db, stranger, "zoltan@example.com").await;
    let mut r = axum::http::Request::builder().method("POST").uri(format!("/v1/people/{}/attachments?name=passport.pdf&private=true", p.ada));
    for (n, v) in &p.staff.headers {
        r = r.header(n, v);
    }
    let put = tower::ServiceExt::oneshot(harbor::app::router(p.app.clone()), r.body(axum::body::Body::from("%PDF-1.7 x")).unwrap()).await.unwrap();
    assert_eq!(put.status(), 201);
    let listed = papers(&p, p.ada).await["attachments"][0].clone();
    assert_eq!(listed["name"], "Private file");
    let file = format!("/v1/attachments/{}/file", id(&listed));
    let export = format!("/v1/people/{}/export", p.ada);
    assert_eq!((p.staff.get(&file).await.status.as_u16(), p.post(&export, json!({})).await.status.as_u16()), (403, 403));

    sqlx::query("UPDATE platform.api_key SET permissions = permissions || ARRAY['health.read', 'export.read']").execute(db).await.unwrap();
    assert_eq!(p.staff.get(&file).await.status, 200);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'attachment.read'").await, 1);
    let r = p.post(&export, json!({})).await;
    assert_eq!(r.status, 202, "{}", r.body);
    p.app.run(Job::Export(id(&r.body)), None).await.unwrap();
    let key: String = p.one("SELECT object_key FROM platform.export").await;
    let bytes = p.app.files.get(&key).await.unwrap().unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut all = String::new();
    let names: Vec<String> = zip.file_names().map(String::from).collect();
    for n in names.iter().filter(|n| n.ends_with(".json")) {
        std::io::Read::read_to_string(&mut zip.by_name(n).unwrap(), &mut all).unwrap();
    }
    for there in [
        "people.person.json",
        "people.person_contact.json",
        "billing.account.json",
        "memberships.membership.json",
        "documents.document.json",
        "documents.answer.json",
        "platform.audit_log.json",
    ] {
        assert!(names.iter().any(|n| n == there), "{there} is missing from {names:?}");
    }
    assert_eq!((names.iter().filter(|n| n.starts_with("papers/")).count(), names.iter().filter(|n| n.starts_with("files/")).count()), (1, 1));
    assert!(all.contains("An inhaler") && !all.contains("Zoltan") && !all.contains("token_hash"));
}
