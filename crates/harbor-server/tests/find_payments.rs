//! A payment is found by whatever somebody has in hand, and only where they may look.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, month, world};
use common::{Browser, app, list_file};
use harbor::billing::provider::{About, Payout, PayoutLine};
use serde_json::{Value, json};
use sqlx::PgPool;

fn ids(page: &Value) -> Vec<String> {
    page["rows"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()).collect()
}
/// The payments a question finds, page by page.
async fn asked(w: &World, question: &str) -> Vec<String> {
    let (mut all, mut after, mut total) = (Vec::new(), String::new(), 0);
    loop {
        let page = w.get(&format!("/v1/payments/page?limit=2&{question}{after}")).await;
        all.extend(ids(&page));
        total = total.max(page["total"]["count"].as_i64().unwrap_or(0));
        match page["next"].as_str() {
            Some(next) => after = format!("&after={next}"),
            None => break,
        }
    }
    assert_eq!(all.len() as i64, total, "{question}: the count is the one of the rows");
    all
}
async fn found(w: &World, search: &str) -> Vec<String> {
    let text: String = search.bytes().map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
    asked(w, &format!("search={text}")).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_found_by_whatever_somebody_has(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", ""]).await;
    w.billed().await;
    sqlx::query("UPDATE billing.payment_method SET label = 'Visa ending 3270' WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let check = json!({ "account_id": w.accounts[3], "amount_minor": 4_200, "how": "check", "reference": "Check 1187" });
    let check = w.done("POST", "/v1/payments", check).await["id"].as_str().unwrap().to_string();
    let (first, second) = (w.last(0).await, w.last(1).await);
    let id = second.0.to_string();

    let newest: Vec<String> = sqlx::query_scalar("SELECT id::text FROM billing.payment ORDER BY created_at DESC, id DESC").fetch_all(&w.pool).await.unwrap();
    assert_eq!(asked(&w, "").await, newest);
    assert_eq!(asked(&w, "sort=on").await, newest.iter().rev().cloned().collect::<Vec<_>>());
    assert_eq!(found(&w, "129.00").await.len(), 3);
    assert_eq!(found(&w, "$129 3270").await, std::slice::from_ref(&id));
    assert_eq!(found(&w, "3270").await, std::slice::from_ref(&id));
    assert_eq!(found(&w, "ada1").await.len(), 0, "a word with digits is no name");
    assert_eq!(found(&w, "!!").await.len(), 0);
    assert_eq!(found(&w, "moss").await.len(), 4);
    assert_eq!(found(&w, "42").await, std::slice::from_ref(&check));
    assert_eq!(found(&w, second.2.as_deref().unwrap()).await, std::slice::from_ref(&id));
    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT platform.today($1)").bind(w.club).fetch_one(&w.pool).await.unwrap();
    let before = today.pred_opt().unwrap();
    assert_eq!(found(&w, &today.format("%-d %b 3270").to_string()).await, std::slice::from_ref(&id));
    assert_eq!(found(&w, &format!("{before} 129.00")).await.len(), 0);

    let number = w.get(&format!("/v1/payments/{id}")).await["paid"][0]["number"].as_str().unwrap().to_string();
    assert_eq!(found(&w, &number).await, std::slice::from_ref(&id));
    let line =
        PayoutLine { what: None, line_ref: "1".into(), kind: "payment".into(), provider_ref: first.2, payment_ref: None, gross_minor: 12_900, fee_minor: 0 };
    let payout = Payout { provider_ref: "po_77".into(), arrived_on: month().0, net_minor: 12_900, currency: "USD".into(), lines: vec![line] };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "1").await, StatusCode::OK);
    assert_eq!(found(&w, "po_77").await, [first.0.to_string()]);

    for (question, n) in [
        ("where=how:any:check".to_string(), 1),
        ("where=how:any:check&search=129.00".into(), 0),
        ("where=amount:over:4200".into(), 3),
        ("where=amount:under:4201".into(), 1),
        ("where=amount:over:0&where=currency:any:GBP".into(), 0),
        (format!("where=on:from:{today}&where=on:to:{today}"), 4),
        (format!("where=on:to:{before}"), 0),
        (format!("where=club_id:any:{}", w.club), 4),
    ] {
        assert_eq!(asked(&w, &question).await.len(), n, "{question}");
    }
    for bad in ["where=status:any:x", "where=how:any:x", "after=x", "scope=club:x", "sort=amount"] {
        assert_eq!(w.desk.get(&format!("/v1/payments/page?{bad}")).await.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    assert_eq!(w.get("/v1/payments/marks").await["marks"][0]["position"], 0);
}

/// Words that can be names are looked for together, and find what fits each of them by itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn several_words_find_what_each_of_them_finds(pool: PgPool) {
    let w = world(app(pool), &["", "", "", "", ""]).await;
    let names = [("Ada", "van der Berg"), ("José", "Núñez Berg"), ("Berg", "Moss"), ("Leo", "Moss"), ("100%", "Under_Score")];
    for (account, (first, last)) in w.accounts.iter().zip(names) {
        sqlx::query("UPDATE people.person p SET first_name = $2, last_name = $3 FROM billing.account a WHERE a.id = $1 AND p.id = a.person_id")
            .bind(account)
            .bind(first)
            .bind(last)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    // "harbor" stands only in an address of Leo, and one company has the names of two people.
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) SELECT gen_random_uuid(), person_id, 'email', 'harbor@example.com', false FROM billing.account WHERE id = $1")
        .bind(w.accounts[3])
        .execute(&w.pool)
        .await
        .unwrap();
    let company: uuid::Uuid = sqlx::query_scalar(
        "WITH c AS (INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Moss van Berg Ltd') RETURNING id)
         INSERT INTO billing.account (id, company_id, club_id, currency) SELECT gen_random_uuid(), id, $1, 'USD' FROM c RETURNING id",
    )
    .bind(w.club)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    // A word can be a name and a reference, and two payments have the name of somebody else as theirs.
    let paid =
        [(w.accounts[0], "Moss"), (w.accounts[1], "Check 9"), (w.accounts[2], "Berg"), (w.accounts[3], "BERG"), (w.accounts[4], "Moss"), (company, "Wire 7")];
    for (account, reference) in paid {
        w.done("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": 4_200, "how": "check", "reference": reference, "more_than_owed": true }))
            .await;
    }
    let words = [
        "ada",
        "van",
        "der",
        "berg",
        "josé",
        "jose",
        "núñez",
        "moss",
        "leo",
        "harbor",
        "ltd",
        "under",
        "100%",
        "under_score",
        "harbor@example.com",
        "nobody",
        "4200",
        "42.00",
        "9",
        "mo",
        "BERG",
        "!!",
    ];
    let mut alone = std::collections::HashMap::new();
    for word in words {
        alone.insert(word, found(&w, word).await);
    }
    let mut several = 0;
    let mut asks: Vec<Vec<&str>> = words.iter().flat_map(|a| words.iter().map(|b| vec![*a, *b])).collect();
    asks.extend([
        vec!["ada", "van", "der", "berg"],
        vec!["berg", "moss", "ada"],
        vec!["moss", "berg", "van", "42.00"],
        vec!["josé", "núñez", "berg", "9"],
        vec!["leo", "berg", "moss"],
    ]);
    for ask in asks {
        let each: Vec<String> = alone[ask[0]].iter().filter(|id| ask.iter().all(|word| alone[word].contains(id))).cloned().collect();
        several += usize::from(!each.is_empty() && ask[0] != *ask.last().unwrap());
        assert_eq!(found(&w, &ask.join(" ")).await, each, "{ask:?}");
    }
    assert!(several > 40, "{several}");
    // Ada van der Berg paid with "Moss" as the reference, and Leo Moss with "BERG".
    assert_eq!((found(&w, "ada moss").await.len(), found(&w, "leo berg").await.len(), found(&w, "moss berg").await.len()), (1, 1, 4));
}

/// Every payment stands under the one status its row says, and what somebody should look at is found besides.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_status_finds_what_the_rows_say(pool: PgPool) {
    let w = world(app(pool), &["good"; 10]).await;
    w.billed().await;
    let mut of = Vec::new();
    for n in 0..10 {
        of.push(w.last(n).await.0);
    }
    let back = About::Dispute {
        payment_ref: format!("demo_{}", of[5].simple()),
        provider_ref: "d5".into(),
        amount_minor: 12_900,
        state: "lost".into(),
        reason: None,
        code: Some("unrecognized".into()),
        answer_by: None,
    };
    assert_eq!(w.notice(back, "back").await, StatusCode::OK);
    // Only what a row says is tried here, not how it came to be so.
    let lay = format!(
        "SET session_replication_role = replica;
         UPDATE billing.payment SET look = 'Less was owed.' WHERE id = '{0}';
         INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor)
           SELECT gen_random_uuid(), p.id, p.account_id, x.minor, p.currency, 'Asked', false, x.state, '{{}}'
           FROM (VALUES ('{1}'::uuid, 12900, 'done'), ('{2}'::uuid, 900, 'done'), ('{3}'::uuid, 900, 'failed')) x (id, minor, state) JOIN billing.payment p ON p.id = x.id;
         INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, counted_minor, state, created_at) VALUES
           (gen_random_uuid(), '{4}', 'd4', 12900, 12900, 'open', now()),
           (gen_random_uuid(), '{0}', 'd0', 12900, 12900, 'won', now()), (gen_random_uuid(), '{5}', 'capture:6', 12900, 12900, 'open', now() - interval '20 days');
         UPDATE billing.payment SET state = 'declined', taken_minor = NULL, decline_text = 'The bank did not accept it.' WHERE id = '{6}';
         UPDATE billing.payment SET state = 'sent', taken_minor = NULL WHERE id = '{7}';
         UPDATE billing.payment SET state = 'pending', taken_minor = NULL, created_at = now() - interval '90 days' WHERE id = '{8}';
         SET session_replication_role = origin;",
        of[0], of[1], of[2], of[3], of[4], of[6], of[7], of[8], of[9]
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(lay)).execute(&w.pool).await.unwrap();
    let page = w.get("/v1/payments/page?limit=200").await;
    let says = |n: usize| page["rows"].as_array().unwrap().iter().find(|p| p["id"] == json!(of[n])).unwrap().clone();
    let words = ["paid", "refunded", "partly_refunded", "paid", "disputed", "taken_back", "not_collected", "declined", "sent", "pending"];
    for (n, word) in words.into_iter().enumerate() {
        assert_eq!(says(n)["standing"], word, "{n}");
        assert_eq!(w.get(&format!("/v1/payments/{}", of[n])).await["standing"], word, "{n}: the payment by itself says the same");
    }
    assert_eq!((&says(5)["in_short"], &says(3)["in_short"]), (&json!("Payer did not recognize it"), &Value::Null));
    assert!(says(9)["look"].is_string() && says(9)["in_short"] == "No answer for too long");
    for (status, those) in [
        ("paid", &[0, 3][..]),
        ("refunded", &[1, 2]),
        ("taken_back", &[4, 5]),
        ("declined", &[7]),
        ("open", &[6, 8, 9]),
        ("look", &[0, 5, 6, 9]),
        ("refunded,declined", &[1, 2, 7]),
    ] {
        let (mut here, mut there) = (asked(&w, &format!("where=status:any:{status}")).await, those.iter().map(|n| of[*n].to_string()).collect::<Vec<_>>());
        here.sort_unstable();
        there.sort_unstable();
        assert_eq!(here, there, "{status}");
    }

    // A file says the same of each, in words, and finds as many.
    let boss = Browser::staff(&w.app, "boss@example.com", &[("Administrator", None)]).await;
    let columns = ["name", "status", "why", "refunded", "amount"];
    let file = async |ask: Value| list_file(&w.app, &boss, ask).await;
    let its = file(json!({ "list": "payments", "columns": columns })).await;
    assert_eq!(its[0], ["Payer", "Status", "What happened", "Refunded", "Amount", "Currency"]);
    let said = page["rows"].as_array().unwrap().iter().map(|p| {
        let word = match p["standing"].as_str().unwrap() {
            "partly_refunded" => "Partly refunded",
            "not_collected" => "Not collected yet",
            "taken_back" => "Taken back",
            "sent" => "Being charged",
            "pending" => "On its way",
            "refunded" => "Refunded",
            "disputed" => "Disputed",
            "declined" => "Declined",
            _ => "Paid",
        };
        let back = format!("{:.2}", p["refunded_minor"].as_i64().unwrap() as f64 / 100.0);
        [p["payer"].as_str().unwrap(), word, p["in_short"].as_str().unwrap_or_default(), &back, "129.00", "USD"].map(String::from).to_vec()
    });
    assert_eq!(its[1..], said.collect::<Vec<_>>());
    for (ask, n) in [("status:any:look", 4), ("status:any:taken_back", 2), ("status:any:refunded,declined", 3)] {
        assert_eq!(file(json!({ "list": "payments", "where": [ask] })).await.len(), 1 + n, "{ask}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_finds_a_payment_of_another_club(pool: PgPool) {
    let here = world(app(pool), &["good"]).await;
    let there = billing_help::club(here.app.clone(), "North", &["good"]).await;
    here.billed().await;
    there.billed().await;
    sqlx::query("UPDATE billing.payment SET look = 'The provider took another amount.'").execute(&here.pool).await.unwrap();
    Browser::staff(&here.app, "ada@example.com", &[]).await;
    let clerk = Browser::staff(&here.app, "grace@example.com", &[("Finance", Some(vec![here.club]))]).await;
    let theirs = there.last(0).await;
    for (question, n) in [
        (String::new(), 1),
        ("search=129.00".into(), 1),
        ("search=4242".into(), 1),
        ("search=moss".into(), 1),
        ("where=status:any:look".into(), 1),
        (format!("search={}", theirs.2.unwrap()), 0),
        (format!("where=club_id:any:{}", there.club), 0),
        (format!("where=id:any:{}", theirs.0), 0),
    ] {
        let page = clerk.get(&format!("/v1/payments/page?{question}")).await.body;
        assert!(page["rows"].as_array().unwrap().iter().all(|p| p["club_id"] == json!(here.club)), "{question}");
        assert_eq!((ids(&page).len(), page["total"]["count"].as_u64()), (n, Some(n as u64)), "{question}");
        assert_eq!(clerk.get(&format!("/v1/payments/marks?{question}")).await.status, StatusCode::OK, "{question}");
    }
    assert_eq!(clerk.get(&format!("/v1/payments/page?scope=club:{}", there.club)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    // The words of a search are read for a file as for the page, and hold to the same clubs.
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Takes out', ARRAY['billing.read', 'export.read'])").execute(&here.pool).await.unwrap();
    let takes = Browser::staff(&here.app, "omar@example.com", &[("Takes out", Some(vec![here.club]))]).await;
    for (search, n) in [("129.00", 1), ("4242", 1), ("moss", 1), (there.last(0).await.2.unwrap().as_str(), 0)] {
        let file = list_file(&here.app, &takes, json!({ "list": "payments", "search": search, "columns": ["name", "club", "how", "on"] })).await;
        assert_eq!(file.len(), 1 + n, "{search}");
        assert!(file[1..].iter().all(|r| r[2].contains("4242") && r[3].len() == 10), "{file:?}");
    }
    assert_eq!(clerk.post("/v1/list-exports", json!({ "list": "payments" })).await.status, StatusCode::FORBIDDEN);
    let kept = clerk.post("/v1/views", json!({ "list": "payments", "name": "Declined", "query": "where=status:any:declined&sort=-on" })).await;
    assert_eq!(kept.status, StatusCode::CREATED, "{}", kept.body);
    let desk = Browser::staff(&here.app, "jo@example.com", &[("Front desk", Some(vec![here.club]))]).await;
    assert_eq!(desk.get("/v1/views?list=payments").await.status, StatusCode::FORBIDDEN);
    for part in ["page", "marks"] {
        assert_eq!(desk.get(&format!("/v1/payments/{part}")).await.status, StatusCode::FORBIDDEN, "{part}");
    }
}
