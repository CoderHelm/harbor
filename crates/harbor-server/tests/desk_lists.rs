//! The long lists of the desk: who came in, what was sold and what is on the shelf.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{ALLOWED, Place, id, place};
use common::{Browser, Client, with_person};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn page(who: &Client, list: &str, query: &str) -> Value {
    let r = who.get(&format!("/v1/{list}/page?{query}")).await;
    assert_eq!(r.status, 200, "{list} {query}: {}", r.body);
    r.body
}
async fn each(who: &Client, list: &str, query: &str, field: &str) -> Vec<String> {
    let page = page(who, list, query).await;
    page["rows"].as_array().unwrap().iter().map(|r| r[field].as_str().map_or_else(|| r[field].to_string(), String::from)).collect()
}

/// An entry of each kind, a minute apart, and one at the other club.
async fn came(p: &Place) {
    sqlx::query(
        "INSERT INTO access.entry (id, club_id, point_id, person_id, let_in, how, reason, words, overruled, note, actor, happened_at)
         SELECT gen_random_uuid(), CASE WHEN n = 6 THEN $2 ELSE $1 END, CASE WHEN n = 6 THEN NULL ELSE $3 END, who, let_in, how, reason, words, note IS NOT NULL, note,
           '{\"kind\": \"staff\", \"name\": \"Sam\"}', timestamptz '2030-01-02 04:58Z' + make_interval(mins => n)
         FROM (VALUES (0, $4, true, 'card', 'ok', 'Family', NULL), (1, $4, true, 'no_card', 'owes', 'Overdue: 129.00 USD.', 'Pays on Friday'), (2, $5, false, 'card', 'unsigned', 'Not signed.', NULL),
           (3, NULL, false, 'card', 'not_read', 'Scan it again.', NULL), (4, $4, true, 'card', 'ok', 'Family', NULL), (5, $5, true, 'code', 'ok', 'Family', NULL), (6, $4, true, 'code', 'ok', 'Family', NULL))
           x (n, who, let_in, how, reason, words, note)",
    )
    .bind(p.club)
    .bind(p.other_club)
    .bind(p.desk)
    .bind(p.ada)
    .bind(p.leo)
    .execute(&p.app.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO access.entry_undone (entry_id, actor) SELECT id, '{}' FROM access.entry WHERE happened_at = '2030-01-02 05:02Z'")
        .execute(&p.app.pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn check_ins_are_found_by_day_answer_reason_and_person(pool: PgPool) {
    let p = place(pool).await;
    came(&p).await;
    let list = "desk/entries";
    let newest = page(&p.staff, list, "").await;
    assert_eq!(newest["total"], json!({ "count": 7, "exact": true }));
    let answers = async |query: &str| each(&p.staff, list, query, "answer").await;
    assert_eq!(answers("").await, ["in", "in", "undone", "not_read", "refused", "anyway", "in"]);
    assert_eq!(answers("sort=happened_at&limit=2").await, ["in", "anyway"]);
    for (answer, many) in [("in", 3), ("anyway", 1), ("refused", 1), ("not_read", 1), ("undone", 1), ("refused,not_read", 2)] {
        let found = answers(&format!("where=answer:any:{answer}")).await;
        assert_eq!(found.len(), many, "{answer}");
        assert!(found.iter().all(|a| answer.contains(a.as_str())), "{answer}: {found:?}");
    }
    assert_eq!(answers("where=answer:none:in,undone").await, ["not_read", "refused", "anyway"]);
    // The reason has a field of its own, beside what the desk wrote about it.
    let anyway = page(&p.staff, list, "where=reason:any:owes").await["rows"][0].clone();
    assert_eq!(
        (&anyway["reason"], &anyway["note"], &anyway["by"], &anyway["point"]),
        (&json!("owes"), &json!("Pays on Friday"), &json!("Sam"), &json!("Front desk"))
    );
    // A day begins and ends by the clock of the club: the first two came the evening before.
    assert_eq!(answers("where=happened_at:to:2030-01-01").await, ["anyway", "in"]);
    assert_eq!(answers("where=happened_at:from:2030-01-02&where=happened_at:to:2030-01-02").await.len(), 5);
    assert_eq!(answers("where=how:any:code").await.len(), 2);
    assert_eq!(answers(&format!("where=point_id:any:{}", p.desk)).await.len(), 6);
    assert_eq!(answers(&format!("scope=club:{}", p.other_club)).await, ["in"]);
    assert_eq!(each(&p.staff, list, "search=leo", "name").await, ["Leo Moss", "Leo Moss"]);
    assert_eq!(answers("search=leo&where=answer:any:refused").await, ["refused"]);

    // From the top to the end every row comes once.
    let mut all = Vec::new();
    let mut now = page(&p.staff, list, "limit=3").await;
    loop {
        all.extend(now["rows"].as_array().unwrap().iter().map(id));
        let Some(next) = now["next"].as_str() else { break };
        now = page(&p.staff, list, &format!("limit=3&after={next}")).await;
    }
    let whole: Vec<Uuid> = newest["rows"].as_array().unwrap().iter().map(id).collect();
    assert_eq!(all, whole);
    let marks = p.staff.get("/v1/desk/entries/marks").await.body;
    assert_eq!(marks["marks"].as_array().unwrap().len(), 7);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn sales_say_what_kind_they_are_and_money_that_went_back_is_below_zero(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let item = |name: &str, price: i64| json!({ "club_id": p.club, "name": name, "barcodes": [], "price_minor": price, "tax_rate": 0, "counted": false });
    let towel = id(&p.made("/v1/stock", item("Towel", 500)).await);
    let grip = id(&p.made("/v1/stock", item("Grip", 300)).await);
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    let line = |what: Uuid, unit: i64| json!({ "item_id": what, "quantity": 1, "unit_minor": unit });
    let cash = |n: i64| json!([{ "method": "cash", "amount_minor": n }]);
    let both = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [line(towel, 500), line(grip, 300)],
        "payments": [{ "method": "cash", "amount_minor": 500 }, { "method": "check", "amount_minor": 300, "reference": "1042" }] });
    let sold = p.made("/v1/desk/sales", both).await;
    p.made("/v1/desk/sales", json!({ "club_id": p.club, "point_id": p.desk, "lines": [line(grip, 300)], "payments": cash(300) })).await;
    let towels = sold["lines"].as_array().unwrap().iter().find(|l| l["name"] == "Towel").unwrap()["id"].clone();
    let back = json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": towels, "quantity": 1, "to_shelf": true }], "payments": cash(500) });
    p.made(&format!("/v1/desk/sales/{}/returns", id(&sold)), back).await;

    let list = "desk/sales";
    let all = page(&p.staff, list, "").await;
    let said: Vec<(&str, i64)> = all["rows"].as_array().unwrap().iter().map(|r| (r["kind"].as_str().unwrap(), r["amount_minor"].as_i64().unwrap())).collect();
    assert_eq!(said, [("return", -500), ("sale", 300), ("sale", 800)]);
    assert!(all["sums"].is_null(), "what a club takes in is not added up for the desk: {all}");
    let first = &all["rows"][2];
    assert_eq!(
        (&first["items"], &first["lines"], &first["methods"], &first["person"]),
        (&json!(["Towel", "Grip"]), &json!(2), &json!(["Cash", "Check"]), &json!("Ada Moss"))
    );
    let kinds = async |query: &str| each(&p.staff, list, query, "kind").await;
    assert_eq!(kinds("where=kind:any:return").await, ["return"]);
    assert_eq!(kinds("where=method:any:check").await, ["sale"]);
    assert_eq!(kinds("where=method:any:cash").await.len(), 3);
    assert_eq!(kinds("where=person_id:empty:yes").await, ["sale"]);
    assert_eq!(each(&p.staff, list, "sort=amount", "amount_minor").await, ["-500", "300", "800"]);
    assert_eq!(kinds("where=amount:under:0").await, ["return"]);
    assert_eq!(kinds("where=amount:over:0&where=currency:any:USD").await.len(), 2);
    assert_eq!(kinds("where=amount:over:0&where=currency:any:GBP").await.len(), 0, "an amount is compared in one currency only");
    // By the whole number on the receipt, by the member, and by what was sold.
    assert_eq!(each(&p.staff, list, &format!("search={}", sold["number"]), "id").await, [sold["id"].as_str().unwrap()]);
    assert_eq!(kinds("search=ada%20moss").await.len(), 2);
    assert_eq!(kinds("search=grip").await.len(), 2);
    assert_eq!(kinds("search=nothing").await.len(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_shelf_says_what_runs_low_and_each_club_has_its_own(pool: PgPool) {
    let p = place(pool).await;
    let item = |club: Uuid, name: &str, group: Option<&str>, on_hand: i32, low: Option<i32>| json!({ "club_id": club, "name": name, "category": group, "barcodes": [format!("BC-{name}")], "price_minor": 500, "tax_rate": 0, "counted": true, "low_at": low, "on_hand": on_hand });
    let balls = p.made("/v1/stock", item(p.club, "Balls", Some("Racket"), 2, Some(4))).await;
    p.made("/v1/stock", item(p.club, "Water", Some("Drinks"), 40, Some(4))).await;
    p.made("/v1/stock", item(p.other_club, "Grip", None, 1, None)).await;
    let gone = p.made("/v1/stock", item(p.club, "Old shirt", None, 1, None)).await;
    let names = async |query: &str| -> Vec<String> {
        page(&p.staff, "stock", query).await["rows"].as_array().unwrap().iter().map(|r| r["item"]["name"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names("").await, ["Balls", "Grip", "Old shirt", "Water"]);
    let r = p.post(&format!("/v1/stock/{}/retire", id(&gone)), json!({})).await;
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(names("sort=-on_hand").await, ["Water", "Balls", "Grip"]);
    assert_eq!(names("sort=-missing").await, ["Balls", "Grip", "Water"]);
    assert_eq!(names("where=low:is:yes").await, ["Balls"]);
    assert_eq!(names("where=price:over:0&where=currency:any:USD").await.len(), 3);
    assert_eq!(names("where=price:over:0&where=currency:any:GBP").await.len(), 0);
    assert_eq!(names("search=drinks").await, ["Water"]);
    assert_eq!(names("search=bc-ba").await, ["Balls"]);
    assert_eq!(names(&format!("scope=club:{}", p.other_club)).await, ["Grip"]);
    let row = page(&p.staff, "stock", "where=low:is:yes").await["rows"][0].clone();
    assert_eq!((&row["item"]["id"], &row["item"]["on_hand"], &row["club"]), (&balls["id"], &json!(2), &json!("Tidewater North")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_works_at_one_club_finds_nothing_of_another(pool: PgPool) {
    let p = place(pool).await;
    came(&p).await;
    // The first one to sign in becomes the administrator.
    Browser::staff(&p.app, "owner@example.com", &[]).await;
    let front = Browser::staff(&p.app, "front@example.com", &[("Front desk", Some(vec![p.other_club]))]).await;
    let r = front.get("/v1/desk/entries/page").await;
    assert_eq!((r.status.as_u16(), &r.body["total"]["count"]), (200, &json!(1)), "{}", r.body);
    let named = front.get(&format!("/v1/desk/entries/page?where=person_id:any:{}", p.leo)).await;
    assert_eq!(named.body["total"]["count"], 0);
    for list in ["desk/entries", "desk/sales", "stock"] {
        let other = front.get(&format!("/v1/{list}/page?scope=club:{}", p.club)).await;
        let nowhere = front.get(&format!("/v1/{list}/page?scope=club:{}", Uuid::now_v7())).await;
        assert_eq!((other.status.as_u16(), &other.body["detail"]), (422, &nowhere.body["detail"]), "{list}");
    }
    // Whoever sets up what is sold sees the stock, and nothing else of the desk.
    let without = |rights: &[&str]| ALLOWED.iter().copied().filter(|r| !rights.contains(r)).collect::<Vec<_>>();
    let sets = with_person(&p.app, &without(&["desk.use"])).await;
    let neither = with_person(&p.app, &without(&["desk.use", "access.manage"])).await;
    for what in ["page", "marks"] {
        for list in ["desk/entries", "desk/sales", "stock"] {
            assert_eq!(neither.get(&format!("/v1/{list}/{what}")).await.status, 403, "{list} {what}");
            let status = if list == "stock" { 200 } else { 403 };
            assert_eq!(sets.get(&format!("/v1/{list}/{what}")).await.status, status, "{list} {what}");
        }
    }
}

/// Asks for a file and gives its lines.
async fn file(p: &Place, who: &Browser, body: Value) -> Vec<String> {
    let r = who.post("/v1/list-exports", body).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let job: Uuid = r.body["job_id"].as_str().unwrap().parse().unwrap();
    common::program(&p.app).await.run(Job::Long(job), None).await.unwrap();
    let key: String = sqlx::query_scalar("SELECT object_key FROM platform.long_job WHERE id = $1").bind(job).fetch_one(&p.app.pool).await.unwrap();
    let bytes = p.app.files.get(&key).await.unwrap().unwrap();
    String::from_utf8(bytes).unwrap().trim_start_matches('\u{feff}').lines().map(String::from).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn check_ins_and_stock_go_into_a_file_for_whoever_may_export_and_never_for_the_desk(pool: PgPool) {
    let p = place(pool).await;
    came(&p).await;
    let water =
        json!({ "club_id": p.club, "name": "Water", "category": "Drinks", "barcodes": ["0850001010000"], "price_minor": 250, "tax_rate": 0, "counted": true });
    p.made("/v1/stock", water).await;
    let boss = Browser::staff(&p.app, "boss@example.com", &[("Administrator", None)]).await;
    let runs = Browser::staff(&p.app, "runs@example.com", &[("Club manager", Some(vec![p.club]))]).await;
    let desk = Browser::staff(&p.app, "desk@example.com", &[("Front desk", None)]).await;

    let all = file(&p, &boss, json!({ "list": "desk/entries", "sort": "happened_at" })).await;
    assert_eq!(all[0], "When,Name,Number,Answer,Reason,Note,Where,With,Club,By");
    assert_eq!(all.len(), 8);
    // As the clock of the club showed it, which was still the day before.
    assert!(all[1].starts_with("2030-01-01 23:58,Ada Moss,") && all[1].contains(",Checked in,,"), "{}", all[1]);
    assert!(all[2].contains(",Checked in anyway,Payment overdue,Pays on Friday,Front desk,Without a card,"), "{}", all[2]);
    assert!(all[4].contains(",Card not read,") && all[4].contains(",Not read,,"), "{}", all[4]);
    let theirs = file(&p, &runs, json!({ "list": "desk/entries" })).await;
    assert_eq!((theirs.len(), theirs.iter().any(|l| l.contains("Tidewater South"))), (7, false), "only the club they run");
    let shelf = file(&p, &runs, json!({ "list": "stock", "columns": ["name", "price", "barcode", "on_hand"] })).await;
    assert_eq!(shelf, ["Item,Price,Currency,Barcodes,On hand", "Water,2.50,USD,0850001010000,0"]);

    // The desk sees these lists and keeps views of them. It takes nothing out, and members least of all.
    for list in ["people", "desk/entries", "stock"] {
        for dry_run in [true, false] {
            let r = desk.post("/v1/list-exports", json!({ "list": list, "dry_run": dry_run })).await;
            assert_eq!(r.status, 403, "{list}: {}", r.body);
        }
    }
    assert_eq!(desk.get("/v1/bulk").await.body, json!([]));
    let kept = desk.post("/v1/views", json!({ "list": "desk/entries", "name": "Not checked in", "query": "where=answer:any:refused" })).await;
    assert_eq!(kept.status, 201, "{}", kept.body);
    // What was sold is neither written to a file nor kept as a view, for nobody.
    for path in ["/v1/list-exports", "/v1/views"] {
        assert_eq!(boss.post(path, json!({ "list": "desk/sales", "name": "Cash", "query": "" })).await.status, 422, "{path}");
    }
}
