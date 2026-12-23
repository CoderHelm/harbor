#![allow(clippy::unwrap_used)]
//! Households, rights, blocks, companies, and two records made one.

mod common;

use common::club::*;
use common::with_key;
use serde_json::{Value, json};
use sqlx::PgPool;

fn v(x: &Value) -> Option<i64> {
    x["version"].as_i64()
}

async fn ok(c: &Club, method: &str, path: &str, version: Option<i64>, body: Value) -> Value {
    let r = c.send(method, path, version, body).await;
    assert!(r.status.is_success(), "{path} {} {}", r.status, r.body);
    r.body
}

async fn no(c: &Club, method: &str, path: &str, version: Option<i64>, body: Value, says: &str) {
    let r = c.send(method, path, version, body).await;
    assert!(r.status.is_client_error() && r.body.to_string().contains(says), "{} {} does not say {says}", r.status, r.body);
}

fn place<'a>(home: &'a Value, person: &str) -> &'a Value {
    home["people"].as_array().unwrap().iter().find(|p| p["person_id"] == json!(person)).unwrap()
}

#[sqlx::test]
async fn a_household_from_start_to_finish(pool: PgPool) {
    let c = open(pool).await;
    let home = ok(&c, "POST", "/v1/households", None, json!({ "name": "Moss family", "person_id": ADA })).await;
    let path = format!("/v1/households/{}", home["id"].as_str().unwrap());
    let home = ok(&c, "POST", &format!("{path}/people"), v(&home), json!({ "person_id": BEN, "role": "partner" })).await;
    no(&c, "POST", &format!("{path}/people"), v(&home), json!({ "person_id": BEN, "role": "partner" }), "already").await;
    no(&c, "POST", &format!("{path}/people"), Some(1), json!({ "person_id": DOT, "role": "child" }), "").await;
    let home = ok(&c, "POST", &format!("{path}/people"), v(&home), json!({ "person_id": DOT, "role": "child" })).await;
    let ada = place(&home, ADA).clone();
    no(&c, "PATCH", &format!("/v1/household-people/{}", ada["id"].as_str().unwrap()), v(&ada), json!({ "role": "other" }), "main contact first").await;
    let ben = place(&home, BEN).clone();
    let home = ok(&c, "PATCH", &format!("/v1/household-people/{}", ben["id"].as_str().unwrap()), v(&ben), json!({ "role": "primary" })).await;
    assert_eq!((home["primary_person_id"].as_str(), place(&home, ADA)["role"].as_str()), (Some(BEN), Some("partner")));

    // The main contact moves out, so another adult takes over. The child does not.
    let new = ok(&c, "POST", "/v1/households", None, json!({ "name": "Ben", "person_id": BEN, "leave_others": true })).await;
    let family = c.desk.get(&format!("/v1/people/{DOT}/family")).await.body;
    let left = &family["homes"][0];
    assert_eq!((left["primary_person_id"].as_str(), left["people"].as_array().unwrap().len()), (Some(ADA), 2), "{left}");
    let home = ok(
        &c,
        "POST",
        &format!("/v1/households/{}/people", new["id"].as_str().unwrap()),
        v(&new),
        json!({ "person_id": DOT, "role": "child", "leave_others": true }),
    )
    .await;
    assert_eq!(home["people"].as_array().unwrap().len(), 2);
    let dot = place(&home, DOT).clone();
    let path = format!("/v1/household-people/{}/leave", dot["id"].as_str().unwrap());
    ok(&c, "POST", &path, v(&dot), json!({})).await;
    no(&c, "POST", &path, Some(v(&dot).unwrap() + 1), json!({}), "already").await;
    assert_eq!(c.count("SELECT count(*) FROM people.household_member").await, 5, "every place anyone had stays on record");
    let told = c.desk.get(&format!("/v1/people/{DOT}/timeline")).await.body.to_string();
    assert!(told.contains("Joined the household") && told.contains("Left the household"), "{told}");
}

#[sqlx::test]
async fn rights_are_given_changed_and_ended(pool: PgPool) {
    let c = open(pool).await;
    let kinds = c.desk.get(&format!("/v1/people/{ADA}/family")).await.body["kinds"].clone();
    let kind = kinds[0]["code"].as_str().unwrap().to_string();
    let ask = json!({ "from_person_id": ADA, "to_person_id": DOT, "kind": kind, "rights": ["view", "sign_for"] });
    let tie = ok(&c, "POST", "/v1/relationships", None, ask.clone()).await;
    assert_eq!(tie["rights"], json!(["view", "sign_for"]));
    no(&c, "POST", "/v1/relationships", None, ask, "Change the rights").await;
    no(&c, "POST", "/v1/relationships", None, json!({ "from_person_id": ADA, "to_person_id": ADA, "kind": kind }), "someone else").await;
    no(&c, "POST", "/v1/relationships", None, json!({ "from_person_id": DOT, "to_person_id": ADA, "kind": kind, "rights": ["sign_for"] }), "under 18").await;
    no(&c, "POST", "/v1/relationships", None, json!({ "from_person_id": BEN, "to_person_id": ADA, "kind": kind, "rights": ["fly"] }), "Choose from").await;
    let path = format!("/v1/relationships/{}", tie["id"].as_str().unwrap());
    no(&c, "PATCH", &path, v(&tie), json!({ "rights": [], "ends_on": null }), "at least one").await;
    let tie = ok(&c, "PATCH", &path, v(&tie), json!({ "rights": ["pick_up", "book_for"], "ends_on": day(30) })).await;
    assert_eq!(tie["rights"], json!(["book_for", "pick_up"]));
    let seen = c.desk.get(&format!("/v1/people/{DOT}/family")).await.body["ties"].clone();
    assert_eq!((seen[0]["name"].as_str(), seen[0]["holds"].as_bool()), (Some("Ada Moss"), Some(false)), "{seen}");
    ok(&c, "POST", &format!("{path}/end"), v(&tie), json!({})).await;
    assert_eq!(c.desk.get(&format!("/v1/people/{ADA}/family")).await.body["ties"], json!([]), "gone the moment it ends");
}

#[sqlx::test]
async fn a_block_has_a_scope_a_reason_and_an_end(pool: PgPool) {
    let c = open(pool).await;
    let path = format!("/v1/people/{ADA}/blocks");
    no(&c, "POST", &path, None, json!({ "scope": [], "reason": "x" }), "Choose what").await;
    no(&c, "POST", &path, None, json!({ "scope": ["enter"], "reason": " " }), "Say why").await;
    no(&c, "POST", &path, None, json!({ "scope": ["enter"], "reason": "x", "ends_on": day(-3) }), "later day").await;
    let b = ok(&c, "POST", &path, None, json!({ "scope": ["book", "enter"], "reason": "Left the pool gate open", "club_id": NORTH, "ends_on": day(14) })).await;
    assert_eq!((b["scope"].clone(), b["club"].as_str()), (json!(["enter", "book"]), Some("Tidewater North")));
    let lift = format!("/v1/blocks/{}/lift", b["id"].as_str().unwrap());
    ok(&c, "POST", &lift, v(&b), json!({})).await;
    no(&c, "POST", &lift, Some(2), json!({}), "already").await;
    assert_eq!(c.desk.get(&format!("/v1/people/{ADA}/family")).await.body["blocks"], json!([]));
}

async fn company(c: &Club, family: i64, ends: Option<String>) -> (Value, String) {
    let co = ok(c, "POST", "/v1/companies", None, json!({ "name": "Gull Boatyard", "contact_email": "office@example.com" })).await;
    let path = format!("/v1/companies/{}", co["id"].as_str().unwrap());
    let co = ok(
        c,
        "POST",
        &format!("{path}/agreements"),
        None,
        json!({ "name": "Half for everyone", "who_qualifies": "Anyone on the payroll", "basis_points": 5000, "family_allowed": family, "starts_on": day(-10), "ends_on": ends }),
    )
    .await;
    (co, path)
}

#[sqlx::test]
async fn a_company_pays_its_part_for_who_qualifies(pool: PgPool) {
    let c = open(pool).await;
    let (co, path) = company(&c, 1, None).await;
    no(&c, "POST", "/v1/companies", None, json!({ "name": "gull boatyard" }), "already").await;
    let agreement = co["agreements_list"][0]["id"].clone();
    let ask = |holder: &str| json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": holder, "payer_id": holder, "starts_on": day(0), "agreement_id": agreement, "reason": "Through work" });
    no(&c, "POST", "/v1/memberships", None, ask(ADA), "not on the list").await;

    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO people.person_contact (id, person_id, kind, value) VALUES (gen_random_uuid(), '{ADA}', 'email', 'Ada@example.com')"
    )))
    .execute(&c.pool)
    .await
    .unwrap();
    let added = ok(
        &c,
        "POST",
        &format!("{path}/people"),
        None,
        json!({ "people": [{ "email": "ada@example.com", "number": "7" }, { "name": "Nobody Yet", "email": "new@example.com" }] }),
    )
    .await;
    assert_eq!((added["added"].as_i64(), added["matched"].as_i64()), (Some(2), Some(1)), "{added}");
    let again = ok(&c, "POST", &format!("{path}/people"), None, json!({ "people": [{ "email": "ADA@example.com" }] })).await;
    assert_eq!((again["added"].as_i64(), again["already"].as_i64()), (Some(0), Some(1)));

    let ada = ok(&c, "POST", "/v1/memberships", None, ask(ADA)).await;
    no(&c, "POST", "/v1/memberships", None, ask(BEN), "nobody in their household").await;
    let home = ok(&c, "POST", "/v1/households", None, json!({ "name": "Moss", "person_id": ADA })).await;
    let home =
        ok(&c, "POST", &format!("/v1/households/{}/people", home["id"].as_str().unwrap()), v(&home), json!({ "person_id": BEN, "role": "partner" })).await;
    ok(&c, "POST", &format!("/v1/households/{}/people", home["id"].as_str().unwrap()), v(&home), json!({ "person_id": CAM, "role": "other" })).await;
    let ben = ok(&c, "POST", "/v1/memberships", None, ask(BEN)).await;
    no(&c, "POST", "/v1/memberships", None, ask(CAM), "used up").await;

    // Ada leaves the job. Both lose the company's part tomorrow.
    let list = c.desk.get(&path).await.body;
    let place = list["people"].as_array().unwrap().iter().find(|p| p["person_id"] == json!(ADA)).unwrap().clone();
    ok(&c, "POST", &format!("/v1/company-people/{}/leave", place["id"].as_str().unwrap()), v(&place), json!({})).await;
    for m in [&ada, &ben] {
        let held = c.read(m["id"].as_str().unwrap()).await;
        assert!(held["shares"][0]["to"].is_string() && held["ahead"].to_string().contains("No longer on the list"), "{held}");
    }
}

#[sqlx::test]
async fn only_a_person_makes_a_company_pay_more(pool: PgPool) {
    let mut c = open(pool).await;
    let (co, path) = company(&c, 1, Some(day(20))).await;
    let agreement = |family: i64, ends: Option<String>| json!({ "who_qualifies": "Payroll", "family_allowed": family, "ends_on": ends });
    let new = json!({ "name": "All of it", "who_qualifies": "Payroll", "basis_points": 10_000, "starts_on": day(0) });
    let (add, change) = (format!("{path}/agreements"), format!("/v1/company-agreements/{}", co["agreements_list"][0]["id"].as_str().unwrap()));
    let person = std::mem::replace(&mut c.desk, with_key(&c.app, harbor::auth::PERMISSIONS).await);
    let version = v(&co["agreements_list"][0]);
    no(&c, "POST", &add, None, new.clone(), "person").await;
    for more in [agreement(2, Some(day(20))), agreement(1, Some(day(21))), agreement(1, None)] {
        no(&c, "PATCH", &change, version, more, "person").await;
    }
    let less = ok(&c, "PATCH", &change, version, agreement(0, Some(day(10)))).await;

    c.desk = person;
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&c.pool).await.unwrap();
    no(&c, "POST", &add, None, new, "prove_again").await;
    no(&c, "PATCH", &change, v(&less["agreements_list"][0]), agreement(1, Some(day(10))), "prove_again").await;
}

#[sqlx::test]
async fn an_agreement_that_ends_ends_its_part(pool: PgPool) {
    let c = open(pool).await;
    let (co, path) = company(&c, 0, None).await;
    ok(&c, "POST", &format!("{path}/people"), None, json!({ "people": [{ "person_id": ADA }] })).await;
    let a = co["agreements_list"][0].clone();
    let id = c.join(SOLO, ADA, &[], 0).await;
    c.made(&id, json!({ "kind": "start_share", "agreement_id": a["id"] })).await;
    let path = format!("/v1/company-agreements/{}", a["id"].as_str().unwrap());
    ok(&c, "PATCH", &path, v(&a), json!({ "who_qualifies": "Payroll", "family_allowed": 0, "ends_on": day(20) })).await;
    no(&c, "PATCH", &path, v(&a), json!({ "who_qualifies": "Payroll", "family_allowed": 0, "ends_on": day(20) }), "").await;
    let held = c.read(&id).await;
    assert_eq!(held["shares"][0]["to"], json!(day(20)), "{held}");
}

#[sqlx::test]
async fn two_records_become_one_and_nothing_is_lost(pool: PgPool) {
    let c = open(pool).await;
    // Cam is Ada again: a second record with its own contacts, account, note, debt, tie and membership.
    let sql = format!(
        "UPDATE people.person SET last_name = 'Moss', birth_date = NULL WHERE id = '{CAM}';
         INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES (gen_random_uuid(), '{ADA}', 'email', 'ada@example.com', true), (gen_random_uuid(), '{CAM}', 'email', 'ADA@example.com', true), (gen_random_uuid(), '{CAM}', 'phone', '555 0100', true);
         INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES (gen_random_uuid(), '{CAM}', 'old', '77');"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
    let mine = c.join(FAMILY, ADA, &[DOT], 0).await;
    let theirs = c.old(SOLO, CAM, 4900, -400, None).await;
    c.made(&theirs, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(5), "until": day(9) })).await;
    let owes = format!(
        "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
         SELECT gen_random_uuid(), '70000000-0000-7000-8000-000000000001', current_date, code, a.id, amount, 'USD', '{{\"name\":\"Test\"}}' FROM billing.account a, (VALUES ('receivable', 2500), ('opening', -2500)) x(code, amount) WHERE a.person_id = '{CAM}'"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(owes)).execute(&c.pool).await.unwrap();
    // An invoice names the account it was made for, and moves with it.
    let theirs_pays: uuid::Uuid = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1::uuid").bind(CAM).fetch_one(&c.pool).await.unwrap();
    let till = common::with_key(&c.app, &["billing.read", "billing.write"]).await.with("idempotency-key", "invoice");
    let made =
        till.send("POST", "/v1/invoices", Some(json!({ "account_id": theirs_pays, "lines": [{ "description": "Towel", "amount_minor": 1_000 }] }))).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let kind = c.desk.get(&format!("/v1/people/{ADA}/family")).await.body["kinds"][0]["code"].clone();
    ok(
        &c,
        "POST",
        "/v1/relationships",
        None,
        json!({ "from_person_id": CAM, "to_person_id": DOT, "kind": kind, "rights": ["sign_for"], "emails": ["ada@example.com"] }),
    )
    .await;
    ok(
        &c,
        "POST",
        "/v1/relationships",
        None,
        json!({ "from_person_id": ADA, "to_person_id": DOT, "kind": kind, "rights": ["view"], "emails": ["ada@example.com"] }),
    )
    .await;
    ok(&c, "POST", "/v1/relationships", None, json!({ "from_person_id": ADA, "to_person_id": CAM, "kind": kind, "rights": ["view"] })).await;

    let both = c.desk.get(&format!("/v1/people/{ADA}/merge/{CAM}")).await.body;
    assert_eq!(both["stops"], json!([]), "{both}");
    let body = |version: Option<i64>| json!({ "other_id": CAM, "other_version": version, "take": ["phone"], "reason": "Same card and address" });
    let path = format!("/v1/people/{ADA}/merge");
    no(&c, "POST", &path, v(&both["keep"]), body(Some(99)), "").await;
    no(&c, "POST", &format!("/v1/people/{ADA}/merge"), v(&both["keep"]), json!({ "other_id": ADA, "other_version": 1, "reason": "x" }), "same one").await;
    ok(&c, "POST", &path, v(&both["keep"]), body(v(&both["other"]))).await;

    // The old id goes on working everywhere.
    assert_eq!(c.desk.get(&format!("/v1/people/{CAM}")).await.body["id"], json!(ADA));
    let held = c.desk.get(&format!("/v1/people/{CAM}/memberships")).await.body;
    let ids: Vec<&str> = held.as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&mine.as_str()) && ids.contains(&theirs.as_str()), "{held}");
    let solo = c.read(&theirs).await;
    assert_eq!((solo["holder_id"].as_str(), solo["payer_id"].as_str()), (Some(ADA), Some(ADA)), "{solo}");
    // What was planned on the old record still takes effect, and new changes work.
    c.settle(5).await;
    assert_eq!(c.row(&theirs).await.0, "frozen");
    c.made(&mine, json!({ "kind": "add_person", "person_id": BEN })).await;

    let (owed,): (i64,) = sqlx::query_as("SELECT sum(e.amount_minor)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = $1::uuid AND a.merged_into IS NULL AND e.ledger_code = 'receivable'").bind(ADA).fetch_one(&c.pool).await.unwrap();
    assert_eq!(owed, 3500, "the debt came along");
    let invoices: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT a.person_id FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.merged_into IS NULL")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert_eq!(invoices, [ADA.parse::<uuid::Uuid>().unwrap()], "and so did the invoice");
    assert_eq!(c.count("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry").await, 0);
    let family = c.desk.get(&format!("/v1/people/{ADA}/family")).await.body;
    assert_eq!(
        (family["ties"].as_array().unwrap().len(), family["ties"][0]["rights"].as_array().unwrap().len()),
        (1, 2),
        "one tie to Dot with both rights: {family}"
    );
    assert_eq!(family["merged"][0]["reason"], json!("Same card and address"));
    let found = c.desk.get("/v1/people?search=moss").await.body.to_string();
    assert!(!found.contains(CAM), "the closed record is not found any more");
    assert!(sqlx::query("DELETE FROM people.person_merge").execute(&c.pool).await.is_err());
    no(&c, "POST", &format!("/v1/people/{BEN}/merge"), Some(1), json!({ "other_id": CAM, "other_version": 2, "reason": "x" }), "already").await;
}

#[sqlx::test]
async fn what_staff_said_and_a_block_survive_when_two_records_become_one(pool: PgPool) {
    let c = open(pool).await;
    sqlx::query("UPDATE people.person SET birth_date = NULL").execute(&c.pool).await.unwrap();
    let say = async |id: &str, adult: bool| ok(&c, "PUT", &format!("/v1/people/{id}/adult"), None, json!({ "adult": adult, "how": "Saw a card" })).await;
    // Ada: only the other record says something. Ben: both do, and the one that is kept counts.
    say(CAM, false).await;
    say(BEN, true).await;
    say(DOT, false).await;
    ok(&c, "POST", &format!("/v1/people/{CAM}/blocks"), None, json!({ "scope": ["sign_in"], "reason": "Asked us to" })).await;
    for (keep, gone, adult) in [(ADA, CAM, false), (BEN, DOT, true)] {
        let both = c.desk.get(&format!("/v1/people/{keep}/merge/{gone}")).await.body;
        let body = json!({ "other_id": gone, "other_version": both["other"]["version"], "reason": "The same person" });
        ok(&c, "POST", &format!("/v1/people/{keep}/merge"), v(&both["keep"]), body).await;
        let kept = c.desk.get(&format!("/v1/people/{keep}")).await.body;
        assert_eq!((&kept["adult_said"], &kept["adult"]), (&json!(adult), &json!(adult)), "{kept}");
    }
    let out = |id: &str| sqlx::query_scalar::<_, bool>("SELECT people.kept_out($1::uuid)").bind(id.to_string()).fetch_one(&c.pool);
    assert_eq!((out(ADA).await.unwrap(), out(BEN).await.unwrap()), (true, false));
}

#[sqlx::test]
async fn one_membership_on_both_records_has_to_be_settled_first(pool: PgPool) {
    let c = open(pool).await;
    c.join(FAMILY, ADA, &[BEN], 0).await;
    let both = c.desk.get(&format!("/v1/people/{ADA}/merge/{BEN}")).await.body;
    assert!(both["stops"][0]["text"].as_str().unwrap().contains("covers both records"), "{both}");
    assert!(both["doubts"][0].as_str().unwrap().contains("birth dates differ"));
    let body = json!({ "other_id": BEN, "other_version": both["other"]["version"], "reason": "x" });
    no(&c, "POST", &format!("/v1/people/{ADA}/merge"), v(&both["keep"]), body, "covers both").await;
}

#[sqlx::test]
async fn two_merges_at_once_make_one(pool: PgPool) {
    let c = open(pool).await;
    let (a, b) = (format!("/v1/people/{ADA}/merge"), format!("/v1/people/{BEN}/merge"));
    let (one, two) = tokio::join!(
        c.post(&a, Some(1), json!({ "other_id": BEN, "other_version": 1, "reason": "x" })),
        c.post(&b, Some(1), json!({ "other_id": ADA, "other_version": 1, "reason": "x" }))
    );
    let mut all = [one.status.as_u16(), two.status.as_u16()];
    all.sort();
    assert_eq!(all, [200, 409], "{} {}", one.body, two.body);
}
