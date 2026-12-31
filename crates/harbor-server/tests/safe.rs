//! What a club can promise about signed papers: who signed, that nothing was changed since, how long they are kept,
//! and that a person gets everything about them.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, email, id, member, person, place};
use common::{Browser, Client, Reply};
use harbor::app::{App, Job, Work};
use harbor::files::Files;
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

/// Somebody signed in to the back office.
async fn staff(p: &Place, name: &str) -> Client {
    let (token, _) = harbor::auth::sign_in_link(&p.app.pool, &format!("{name}@example.com").to_lowercase(), name).await.unwrap();
    let r = Client::new(&p.app).with("x-harbor-request", "1").send("POST", "/v1/session", Some(json!({ "token": token }))).await;
    sqlx::query("INSERT INTO platform.role_grant (staff_user_id, role_id) SELECT u.id, r.id FROM platform.staff_user u, platform.role r WHERE u.name = $1 AND r.everything ON CONFLICT DO NOTHING")
        .bind(name)
        .execute(&p.app.pool)
        .await
        .unwrap();
    let cookie = r.headers["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    Client::new(&p.app).with("cookie", &cookie).with("x-harbor-request", "1")
}

/// Sends a file as a browser would, with what it says about itself.
async fn sends(p: &Place, method: &str, path: &str, says: &str, bytes: &[u8]) -> (u16, Value) {
    let mut r = axum::http::Request::builder().method(method).uri(path).header("content-type", says);
    for (n, v) in &p.staff.headers {
        r = r.header(n, v);
    }
    let reply = tower::ServiceExt::oneshot(harbor::app::router(p.app.clone()), r.body(axum::body::Body::from(bytes.to_vec())).unwrap()).await.unwrap();
    let status = reply.status().as_u16();
    let bytes = axum::body::to_bytes(reply.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn opened(p: &Place, who: Uuid) -> Client {
    let r = ask(p, who).await;
    assert_eq!(r.status, 201, "{}", r.body);
    Client::new(&p.app).with("x-harbor-link", r.body["url"].as_str().unwrap().split_once('#').unwrap().1)
}

/// Signs the paper of this person.
async fn signs(phone: &Client, who: Uuid, name: &str, answers: Value) -> Reply {
    agrees(phone).await;
    let page = phone.get("/v1/sign").await.body;
    let paper = page["papers"].as_array().unwrap().iter().find(|x| x["person_id"] == json!(who)).unwrap_or_else(|| panic!("{page}")).clone();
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
    let tried: Vec<(Uuid, Value)> =
        sqlx::query_as("SELECT person_id, after FROM platform.audit_log WHERE action = 'sign_code.refused'").fetch_all(&p.app.pool).await.unwrap();
    assert_eq!(tried, [(p.ada, json!({}))], "one line, and never the code");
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
    assert_eq!(signs(&mine, p.ada, "Ada Moss", json!({})).await.status, 200);
    let doc = papers(&p, p.ada).await["documents"][0].clone();
    assert_eq!(doc["proven_by"], "ada@example.com");
    assert_eq!(phone.get(&format!("/v1/sign/copies/{}", id(&doc))).await.status, 401);
    // What was sent is not left lying about for staff to read.
    assert!(p.one::<bool>("SELECT bool_and(body = 'The code is not shown.' AND html IS NULL) FROM messages.message WHERE kind = 'sign_code'").await);
    // Codes are not sent without end.
    let phone = opened(&p, p.leo).await;
    // One that could not go before it ran out does not go hours later.
    phone.send("POST", "/v1/sign/code", None).await;
    let late = "UPDATE messages.message SET holds = jsonb_build_object('until', (holds ->> 'until')::timestamptz - interval '10 minutes') WHERE kind = 'sign_code' AND state = 'waiting'";
    assert_eq!(sqlx::query(late).execute(&p.app.pool).await.unwrap().rows_affected(), 1);
    p.app.run(Job::Send, None).await.unwrap();
    let went: (String, String) =
        sqlx::query_as("SELECT state, body FROM messages.message WHERE kind = 'sign_code' ORDER BY id DESC LIMIT 1").fetch_one(&p.app.pool).await.unwrap();
    assert_eq!(went, ("not_sent".into(), "The code is not shown.".into()));
    let mut said = Vec::new();
    for _ in 0..6 {
        said.push(phone.send("POST", "/v1/sign/code", None).await.status.as_u16());
    }
    assert_eq!(said, [200, 200, 200, 200, 429, 429]);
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
    let (x, y) = tokio::join!(signs(&a, p.ada, "Ada Moss", json!({})), signs(&b, p.ada, "Ada Moss", json!({})));
    assert_eq!((x.status.as_u16(), y.status.as_u16()), (200, 200), "{} {}", x.body, y.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 1);
    let open = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents.link_item WHERE document_id IS NULL AND person_id = $1");
    assert_eq!(open.bind(p.ada).fetch_one(&p.app.pool).await.unwrap(), 0, "both links know that it is signed");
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
    assert_eq!(signs(&phone, p.leo, "Ada Moss", json!({})).await.status, 409);
    assert_eq!(p.staff.send("PUT", &path, Some(json!({ "how": "Birth certificate seen at the desk" }))).await.status, 200);
    assert_eq!(signs(&phone, p.leo, "Ada Moss", json!({})).await.status, 200);
    assert_eq!(papers(&p, p.leo).await["needed"], json!([]));

    // Another guardian does not agree. The paper stays, and no longer counts.
    let doc = id(&papers(&p, p.leo).await["documents"][0]);
    let back = format!("/v1/documents/{doc}/take-back");
    assert_eq!(p.post(&back, json!({ "why": "" })).await.status, 422);
    assert_eq!(p.post(&back, json!({ "why": "The other parent does not agree" })).await.status, 204);
    assert_eq!(p.post(&back, json!({ "why": "Again" })).await.status, 409);
    let now = papers(&p, p.leo).await;
    assert_eq!((&now["needed"][0]["why"], &now["documents"][0]["taken_back_why"]), (&json!("taken_back"), &json!("The other parent does not agree")));
    assert_eq!(signs(&opened(&p, p.leo).await, p.leo, "Ada Moss", json!({})).await.status, 200);
    assert_eq!(papers(&p, p.leo).await["needed"], json!([]));

    // On the 18th birthday the guardian's signature stops counting, and they sign for themselves.
    sqlx::query("UPDATE people.person SET birth_date = ((now() AT TIME ZONE 'America/New_York')::date - interval '18 years')::date WHERE id = $1")
        .bind(p.leo)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(papers(&p, p.leo).await["needed"][0]["why"], "grown_up");
    assert_eq!(signs(&opened(&p, p.leo).await, p.leo, "Leo Moss", json!({})).await.status, 200);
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
    let all = json!({ "club_id": p.club, "signed_in": "Old Desk", "papers": [row(p.ada, "2024-03-05"), row(Uuid::now_v7(), "2024-03-05"), row(p.ada, "2999-01-01"),
        { "system": "before", "old_id": "M1", "template_id": t, "signed_on": "2024-03-05", "signed_name": "Ada Moss" }] });
    let mut nowhere = all.clone();
    nowhere["signed_in"] = json!(" ");
    assert_eq!(p.post("/v1/documents/signed-before", nowhere).await.body["field"], "signed_in");
    let r = p.post("/v1/documents/signed-before", all.clone()).await;
    assert_eq!((r.status.as_u16(), &r.body["written"], r.body["problems"].as_array().unwrap().len()), (200, &json!(1), 3));
    let r = p.post("/v1/documents/signed-before", all).await;
    assert_eq!((&r.body["written"], &r.body["known"]), (&json!(0), &json!(1)));
    let now = papers(&p, p.ada).await;
    let doc = &now["documents"][0];
    assert_eq!(
        (&now["needed"], &doc["signed_through"], &doc["recorded_by"], &doc["file_sha256"]),
        (&json!([]), &json!("before"), &json!("Jo Ek"), &Value::Null)
    );
    assert!(doc["created_at"].as_str().unwrap().starts_with("2024-03-05"));
    assert_eq!(doc["signed_in"], "Old Desk", "it says where it was signed");
    // Nothing can make it look as though it was signed here, not in the database either.
    let copy = "INSERT INTO documents.document (id, person_id, template_id, kind, title, body, signed_name, signed_as, signed_through, signed_in, recorded_by, signer_person_id, electronic_at) SELECT gen_random_uuid(), person_id, template_id, kind, title, body, signed_name, signed_as, signed_through";
    for (rest, fine) in [
        ("signed_in, recorded_by, NULL::uuid, NULL::timestamptz", true),
        ("NULL, recorded_by, NULL, NULL", false),
        ("signed_in, NULL, NULL, NULL", false),
        ("signed_in, recorded_by, person_id, NULL", false),
        ("signed_in, recorded_by, NULL, now()", false),
    ] {
        let done = sqlx::query(sqlx::AssertSqlSafe(format!("{copy}, {rest} FROM documents.document LIMIT 1"))).execute(db).await;
        assert_eq!(done.is_ok(), fine, "{rest}");
    }
    assert!(sqlx::query("UPDATE documents.document SET signed_through = 'desk', signed_in = NULL").execute(db).await.is_err());
    assert_eq!(p.staff.get(&format!("/v1/documents/{}/file", id(doc))).await.status, 404, "there is no file to show");
    assert_eq!(papers(&p, p.leo).await["needed"][0]["why"], "never", "who is missing one is still asked");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_a_key_brings_in_says_so_and_never_stands_in_for_one_signed_here(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let t = waiver(&p, json!([])).await;
    let mover = common::with_key(&p.app, &["documents.write"]).await;
    let brings = async |who: Uuid, day: &str| {
        let paper = json!({ "person_id": who, "template_id": t, "signed_on": day, "signed_name": "Ada Moss", "by_guardian": who == p.leo });
        mover.send("POST", "/v1/documents/signed-before", Some(json!({ "club_id": p.club, "signed_in": "Old Desk", "papers": [paper] }))).await.body
    };
    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT platform.today($1)").bind(p.club).fetch_one(&p.app.pool).await.unwrap();
    let tomorrow = today.succ_opt().unwrap().to_string();
    let later = brings(p.leo, &tomorrow).await;
    assert_eq!((&later["written"], later["problems"].as_array().unwrap().len()), (&json!(0), 1), "{later}");
    assert_eq!(brings(p.leo, &today.to_string()).await["written"], 1);
    let doc = papers(&p, p.leo).await["documents"][0].clone();
    assert_eq!(
        (&doc["signed_through"], &doc["signed_in"], &doc["recorded_through"], &doc["recorded_by"], &doc["witnessed_by"], &doc["signer"]),
        (&json!("before"), &json!("Old Desk"), &json!("key"), &json!("test"), &Value::Null, &Value::Null)
    );

    // Ada signs here. No key adds one beside it, not for a day before and not once staff have stopped it from counting.
    assert_eq!(signs(&opened(&p, p.ada).await, p.ada, "Ada Moss", json!({})).await.status, 200);
    let signed = papers(&p, p.ada).await["documents"][0].clone();
    for day in ["2024-03-05", &today.to_string()] {
        let no = brings(p.ada, day).await;
        assert_eq!((&no["written"], &no["problems"][0]["detail"]), (&json!(0), &json!("They signed this in Harbor. A key cannot write another one down.")));
    }
    assert_eq!(p.post(&format!("/v1/documents/{}/take-back", id(&signed)), json!({ "why": "Signed by somebody else" })).await.status, 204);
    assert_eq!(brings(p.ada, "2024-03-05").await["written"], 0);
    let now = papers(&p, p.ada).await;
    assert_eq!((now["documents"].as_array().unwrap().len(), &now["documents"][0]["id"], &now["needed"][0]["why"]), (1, &signed["id"], &json!("taken_back")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_are_kept_as_long_as_they_must_be_and_no_longer(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let t = waiver(&p, json!([{ "key": "asthma", "label": "Anything about breathing?", "type": "text", "health": true }])).await;
    assert_eq!(signs(&opened(&p, p.ada).await, p.ada, "Ada Moss", json!({ "asthma": "An inhaler" })).await.status, 200);
    p.post(
        "/v1/documents/signed-before",
        json!({ "signed_in": "Old Desk", "papers": [{ "person_id": p.ada, "template_id": t, "signed_on": "2001-03-05", "signed_name": "Ada Moss" }] }),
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
    let (ben, eva) = (staff(&p, "Ben").await, staff(&p, "Eva").await);
    let agree = format!("{forget}/agree");
    assert_eq!(ben.send("POST", &forget, Some(json!({ "why": "" }))).await.status, 422);
    let r = ben.send("POST", &forget, Some(json!({ "why": "Asked by email" }))).await;
    assert_eq!((r.status.as_u16(), &r.body["goes"], r.body["stays"].as_array().unwrap().len()), (202, &json!(0), 2));
    // It takes a second person who is signed in, and whoever asked is told so before they try.
    let program = common::with_key(&p.app, &["documents.write", "settings.manage"]).await;
    assert_eq!(papers(&p, p.ada).await["forget"]["others_may_agree"], true);
    assert_eq!((ben.send("POST", &agree, None).await.status.as_u16(), program.send("POST", &agree, None).await.status.as_u16()), (409, 403));
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 2);
    assert!(sqlx::query("DELETE FROM documents.document").execute(db).await.is_err());
    assert_eq!(p.post(&format!("{hold}/end"), json!({})).await.status, 204);
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 2, "nobody else has agreed");
    let r = eva.send("POST", &agree, None).await;
    assert_eq!((&r.body["goes"], r.body["stays"][0]["until"].is_string(), &r.body["request"]["approved_by"]), (&json!(1), true, &json!("Eva")), "{}", r.body);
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
    // A line stays for each: what it was, when it was made, who asked, who agreed and why. Nothing of what was in it.
    let lines: Vec<(Value, Value)> =
        sqlx::query_as("SELECT before, after FROM platform.audit_log WHERE action = 'document.cleared' ORDER BY id").fetch_all(db).await.unwrap();
    assert_eq!(lines.len(), 2);
    for (what, because) in &lines {
        assert_eq!((&what["kind"], &what["title"], what["dated"].is_string()), (&json!("waiver"), &json!("Waiver"), true));
        assert_eq!((&because["asked_by"], &because["agreed_by"], &because["reason"]), (&json!("Ben"), &json!("Eva"), &json!("Asked by email")));
    }
    assert!(!p.one::<String>("SELECT string_agg(a::text, ' ') FROM platform.audit_log a").await.contains("inhaler"));
    // The log was only added to, so its seals still fit.
    seal_all(&p).await;
}

/// Seals the whole log, as if its newest hour had passed, and looks at every seal.
async fn seal_all(p: &Place) {
    for sql in [
        "ALTER TABLE platform.audit_log DISABLE TRIGGER USER",
        "UPDATE platform.audit_log SET occurred_at = occurred_at - interval '2 hours'",
        "ALTER TABLE platform.audit_log ENABLE TRIGGER USER",
    ] {
        sqlx::query(sql).execute(&p.app.pool).await.unwrap();
    }
    seal::run(&p.app).await.unwrap();
    assert!(p.one::<i64>("SELECT count(*) FROM platform.audit_seal").await > 0 && seal::check_all(&p.app).await.unwrap().is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_open_dispute_keeps_the_papers_of_everybody_it_is_about(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let membership = member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "ended").await;
    sqlx::query("UPDATE memberships.membership SET starts_on = '2001-01-01', ends_on = '2002-01-01' WHERE id = $1").bind(membership).execute(db).await.unwrap();
    sqlx::query("UPDATE people.person SET birth_date = '1980-01-01' WHERE id = $1").bind(p.leo).execute(db).await.unwrap();
    let t = waiver(&p, json!([])).await;
    let old = |who: Uuid| json!({ "person_id": who, "template_id": t, "signed_on": "2001-03-05", "signed_name": "Ada Moss" });
    p.post("/v1/documents/signed-before", json!({ "signed_in": "Old Desk", "papers": [old(p.ada), old(p.leo)] })).await;
    let payment = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, taken_minor, currency, state, cause, actor)
         SELECT $1, club_id, account_id, 'card', 5000, 5000, 'USD', 'paid', 'staff', '{}' FROM memberships.membership",
    )
    .bind(payment)
    .execute(db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, state) VALUES (gen_random_uuid(), $1, 'one', 5000, 'open')")
        .bind(payment)
        .execute(db)
        .await
        .unwrap();
    let (ben, eva) = (staff(&p, "Ben").await, staff(&p, "Eva").await);
    for who in [p.ada, p.leo] {
        let forget = format!("/v1/people/{who}/papers/forget");
        assert_eq!(ben.send("POST", &forget, Some(json!({ "why": "Asked by email" }))).await.status, 202);
        assert_eq!(eva.send("POST", &format!("{forget}/agree"), None).await.body["goes"], 0);
    }
    let count = async || p.one::<i64>("SELECT count(*) FROM documents.document").await;
    p.app.run(Job::Keep, None).await.unwrap();
    assert!(sqlx::query("DELETE FROM documents.document").execute(db).await.is_err(), "the database refuses as well");
    assert_eq!(count().await, 2);
    sqlx::query("UPDATE billing.dispute SET state = 'won'").execute(db).await.unwrap();
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_only_member_of_staff_can_agree_alone_and_a_wish_can_be_taken_back(pool: PgPool) {
    let p = place(pool).await;
    let ben = staff(&p, "Ben").await;
    // Nobody else may decide about papers.
    sqlx::query("DELETE FROM platform.role_grant g USING platform.staff_user u WHERE u.id = g.staff_user_id AND u.email = 'administrator@example.com'")
        .execute(&p.app.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE platform.role SET permissions = array_remove(permissions, 'settings.manage') WHERE name LIKE 'person-%'")
        .execute(&p.app.pool)
        .await
        .unwrap();
    let forget = format!("/v1/people/{}/papers/forget", p.ada);
    let ask = || ben.send("POST", &forget, Some(json!({ "why": "Asked at the desk" })));
    assert_eq!((ask().await.status.as_u16(), ask().await.status.as_u16()), (202, 409));
    let wish = papers(&p, p.ada).await["forget"].clone();
    assert_eq!((&wish["asked_by"], wish["asked_by_id"].is_string(), &wish["others_may_agree"]), (&json!("Ben"), true, &json!(false)));
    assert_eq!(ben.send("POST", &format!("{forget}/stop"), None).await.status, 204);
    assert_eq!(ben.send("POST", &format!("{forget}/agree"), None).await.status, 404);
    ask().await;
    assert_eq!(ben.send("POST", &format!("{forget}/agree"), None).await.status, 202);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_file_somebody_added_can_run_at_harbors_address(pool: PgPool) {
    let p = place(pool).await;
    let (add, photo) = (format!("/v1/people/{}/attachments?name=paper.pdf", p.ada), format!("/v1/people/{}/photo", p.ada));
    // Called a PDF or a picture, and something else inside.
    for bad in [
        &b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"/>"[..],
        b"<!doctype html><script>alert(1)</script>",
        b"<?xml version=\"1.0\"?><html/>",
        b"\xef\xbb\xbf<html>",
    ] {
        assert_eq!((sends(&p, "POST", &add, "application/pdf", bad).await.0, sends(&p, "PUT", &photo, "image/png", bad).await.0), (422, 422));
    }
    // It begins as a PDF, is named and labelled as a page, and holds a script.
    let both = b"%PDF-1.7 <script>alert(1)</script>";
    let (status, made) = sends(&p, "POST", &format!("/v1/people/{}/attachments?name=evil.html", p.ada), "text/html", both).await;
    assert_eq!(status, 201);
    assert_eq!(sends(&p, "PUT", &photo, "image/svg+xml", &[&[0x89, b'P', b'N', b'G'][..], b"<svg onload=alert(1)>"].concat()).await.0, 204);
    let safe = |r: Reply, kind: &str, name: &str| {
        let head = |n: &str| r.headers[n].to_str().unwrap().to_string();
        assert_eq!((r.status.as_u16(), head("content-type"), head("x-content-type-options")), (200, kind.to_string(), "nosniff".to_string()));
        assert_eq!(head("content-disposition"), format!("attachment; filename=\"{name}\""));
        assert_eq!(head("content-security-policy"), "sandbox; default-src 'none'");
    };
    safe(p.staff.get(&format!("/v1/attachments/{}/file", id(&made))).await, "application/pdf", "evil.html.pdf");
    safe(p.staff.get(&photo).await, "image/png", "photo.png");
    // Somebody who changes what is stored gets nothing out of it either.
    let key: String = p.one("SELECT object_key FROM people.person_photo ORDER BY updated_at DESC LIMIT 1").await;
    p.app.files.put(&key, b"<svg onload=alert(1)>".to_vec()).await.unwrap();
    assert_eq!(p.staff.get(&photo).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_line_says_what_happened_and_holds_no_key(pool: PgPool) {
    let p = place(pool).await;
    let owner = common::with_key(&p.app, &["webhooks.manage"]).await;
    let mut hook = json!({ "name": "Books", "url": "https://books.example.com/in/north-shelf?key=south-shelf", "events": [] });
    let made = owner.send("POST", "/v1/webhooks", Some(hook.clone())).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let path = format!("/v1/webhooks/{}", id(&made.body["endpoint"]));
    hook["on"] = json!(false);
    let off = owner.with("if-match", "\"1\"").send("PUT", &path, Some(hook)).await;
    assert_eq!(off.status, 200, "{}", off.body);
    let lines: Vec<(String, Value)> =
        sqlx::query_as("SELECT action, after FROM platform.audit_log WHERE subject_type = 'webhook' ORDER BY id").fetch_all(&p.app.pool).await.unwrap();
    assert_eq!(lines.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["webhook.added", "webhook.switched_off"]);
    assert!(lines.iter().all(|l| l.1["url"] == "https://books.example.com"), "{lines:?}");
    let all = p.one::<String>("SELECT string_agg(a::text, ' ') FROM platform.audit_log a").await;
    assert!(!all.contains("north-shelf") && !all.contains("south-shelf") && !all.contains("hbs_"));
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
    assert_eq!(signs(&opened(&p, p.ada).await, p.ada, "Ada Moss", json!({ "asthma": "An inhaler" })).await.status, 200);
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

    sqlx::query("UPDATE platform.role SET permissions = permissions || ARRAY['health.read', 'export.read'] WHERE name LIKE 'person-%'")
        .execute(db)
        .await
        .unwrap();
    assert_eq!(p.staff.get(&file).await.status, 200);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'attachment.opened'").await, 1);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'attachment.refused'").await, 1);
    // What is about one person is only for a person, also when a key holds both permissions.
    let key = common::with_key(&p.app, &["health.read", "export.read"]).await;
    assert_eq!(key.send("POST", &export, Some(json!({}))).await.status, 403);
    let boss = Browser::staff(&p.app, "boss@example.com", &[("Administrator", None)]).await;
    let proved = async |minutes: i32| {
        sqlx::query("UPDATE platform.staff_session SET proved_at = now() - make_interval(mins => $1)").bind(minutes).execute(db).await.unwrap();
    };
    proved(11).await;
    let r = boss.post(&export, json!({})).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")));
    proved(0).await;
    let r = boss.post(&export, json!({})).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let copy = id(&r.body);
    p.app.run(Job::Export(copy), None).await.unwrap();
    for what in ["file", "link"] {
        let path = format!("/v1/exports/{copy}/{what}");
        assert_eq!(key.get(&path).await.status, 403, "{what} with a key");
        proved(11).await;
        assert_eq!(boss.get(&path).await.body["type"], "prove_again", "{what}");
        proved(0).await;
        assert_eq!(boss.get(&path).await.status, 200, "{what}");
    }
    let fetched = "SELECT count(*) FROM platform.audit_log WHERE action = 'export.fetched' AND actor ->> 'name' = 'boss' AND person_id IS NOT NULL";
    assert_eq!(p.one::<i64>(fetched).await, 1);
    let key: String = p.one("SELECT object_key FROM platform.export").await;
    let bytes = p.app.files.get(&key).await.unwrap().unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut all = String::new();
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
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

/// An export of one person that a stop cut off goes on. One that never came leaves its day to the next.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_export_that_was_cut_off_goes_on_and_keeps_its_day(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    sqlx::query("UPDATE platform.role SET permissions = permissions || ARRAY['health.read', 'export.read'] WHERE name LIKE 'person-%'")
        .execute(db)
        .await
        .unwrap();
    let ask = async || {
        let r = p.post(&format!("/v1/people/{}/export", p.ada), json!({})).await;
        assert_eq!(r.status, 202, "{}", r.body);
        id(&r.body)
    };
    let read = async |of: Uuid| p.staff.get(&format!("/v1/exports/{of}")).await.body;
    let server = App { work: Work::Here, ..crate::common::program(&p.app).await };
    let first = ask().await;
    // As a server from before the update makes one: without the day it was asked for.
    sqlx::query("UPDATE platform.export SET created_at = now() - interval '9 days'").execute(db).await.unwrap();
    let asked = read(first).await["asked_at"].clone();
    assert_eq!(asked, read(first).await["created_at"]);

    // A file lies where the folder should be, so nothing can be written.
    let file = std::env::temp_dir().join(format!("harbor-no-folder-{first}"));
    std::fs::write(&file, "x").unwrap();
    let broken = App { files: Files::Folder(file), work: Work::Caller, ..server.clone() };
    for tries in 1..=3 {
        assert_eq!(read(first).await["state"], "writing", "before try {tries}");
        broken.run(Job::Export(first), None).await.unwrap();
    }
    let failed = read(first).await;
    assert_eq!(failed["state"], "failed");
    assert!(failed["reason"].as_str().unwrap().starts_with("Harbor began this copy three times"));
    assert!(harbor::watch::overdue(&server).await.unwrap().contains(&("stands_still", 1)));

    let second = ask().await;
    assert_eq!(read(second).await["asked_at"], asked);
    sqlx::query("UPDATE platform.export SET created_at = now() - interval '2 days' WHERE id = $1").bind(second).execute(db).await.unwrap();
    // One round of the regular work leaves whatever finds no room, and all tests here share the few places of one program.
    for _ in 0..150 {
        server.run(Job::Follow, None).await.unwrap();
        if read(second).await["state"] != "writing" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    // The file stays for a day from when it was there, however long ago it was asked for.
    server.run(Job::Tidy, None).await.unwrap();
    let done = read(second).await;
    assert_eq!((&done["state"], &done["asked_at"], done["url"].is_string()), (&json!("done"), &asked, true));
    let third = ask().await;
    assert_ne!(read(third).await["asked_at"], asked, "that one came, so the next has a day of its own");
}

const AHEAD: &str = "Pacific/Kiritimati";
const BEHIND: &str = "Pacific/Pago_Pago";

async fn in_zone(p: &Place, club: Uuid, zone: &str) {
    sqlx::query("UPDATE platform.club SET time_zone = $2 WHERE id = $1").bind(club).bind(zone).execute(&p.app.pool).await.unwrap();
}

/// The two zones are more than a day apart, so it is never the same day in both.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_stays_until_its_day_has_come_at_every_club(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p, json!([])).await;
    in_zone(&p, p.club, AHEAD).await;
    in_zone(&p, p.other_club, BEHIND).await;
    let phone = opened(&p, p.ada).await;
    assert_eq!(signs(&phone, p.ada, "Ada Moss", json!({})).await.status, 200);
    // Signed at noon on the day that makes its seven years end today at the club where it was signed.
    for sql in [
        "UPDATE documents.keep_rule SET by_itself = true",
        "ALTER TABLE documents.document DISABLE TRIGGER USER",
        "UPDATE documents.document SET good_until = NULL, created_at = ((now() AT TIME ZONE 'Pacific/Kiritimati')::date - interval '7 years' + interval '12 hours') AT TIME ZONE 'Pacific/Kiritimati'",
        "ALTER TABLE documents.document ENABLE TRIGGER USER",
    ] {
        sqlx::query(sql).execute(&p.app.pool).await.unwrap();
    }
    let count = async || p.one::<i64>("SELECT count(*) FROM documents.document").await;
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 1, "it is still the day before at the other club");
    assert!(sqlx::query("DELETE FROM documents.document").execute(&p.app.pool).await.is_err());
    in_zone(&p, p.other_club, AHEAD).await;
    p.app.run(Job::Keep, None).await.unwrap();
    assert_eq!(count().await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_guardian_signs_from_the_first_day_at_the_club_to_the_last(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p, json!([])).await;
    for zone in [BEHIND, AHEAD] {
        in_zone(&p, p.club, zone).await;
        in_zone(&p, p.other_club, if zone == AHEAD { BEHIND } else { AHEAD }).await;
        for (from, to, may) in [(0, 0, true), (-9, -1, false), (1, 9, false)] {
            sqlx::query("UPDATE people.relationship SET starts_on = (now() AT TIME ZONE $1)::date + $2, ends_on = (now() AT TIME ZONE $1)::date + $3 WHERE to_person_id = $4")
                .bind(zone)
                .bind(from)
                .bind(to)
                .bind(p.leo)
                .execute(&p.app.pool)
                .await
                .unwrap();
            let r = ask(&p, p.leo).await;
            assert_eq!(r.status.as_u16(), if may { 201 } else { 409 }, "{zone} from {from} to {to}: {}", r.body);
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_harbors_own_pages_may_use_the_camera(pool: PgPool) {
    let app = common::app(pool);
    for path in ["/", "/desk", "/v1/health", "/v1/session"] {
        let r = Client::new(&app).get(path).await;
        assert_eq!(r.headers["permissions-policy"], "camera=(self), geolocation=(), microphone=(), usb=()", "{path}");
    }
}
