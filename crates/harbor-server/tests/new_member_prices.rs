#![allow(clippy::unwrap_used)]
//! The prices a move leaves to look at: where they come from, who publishes them, and what a second import does.

mod common;

use chrono::Duration;
use common::{Browser, Reply, actor, app, day, folder, shape};
use harbor::app::App;
use harbor::imports::run_folder;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

const PAGE: &str = "/v1/prices-for-new-members";
const CLUBS: &str = "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\nC2,Tidewater Quay,Europe/Dublin,EUR,IE\n";

/// How many members of a plan at a club joined so many days ago and pay this.
type Joined<'a> = (usize, &'a str, &'a str, i64, &'a str);

struct Moved {
    app: App,
    ada: Browser,
    ben: Browser,
}

impl Moved {
    async fn new(pool: PgPool) -> Moved {
        let app = app(pool);
        let everything = [("Administrator", None)];
        let (ada, ben) = (Browser::staff(&app, "ada@example.com", &everything).await, Browser::staff(&app, "ben@example.com", &everything).await);
        Moved { app, ada, ben }
    }

    /// Loads the members, each time from the same old system. A row keeps its id when only its price changes.
    async fn load(&self, plans: &[&str], joined: &[Joined<'_>]) {
        let mut files = [
            String::from("id,name,description,billing_cadence,commitment_months,notice_days,people_covered\n"),
            String::from("id,first_name,last_name,birth_date\n"),
            String::from("id,plan_id,club_id,payer_person_id,state,starts_on,ends_on,commitment_ends_on,billed_through,amount,currency\n"),
        ];
        for plan in plans {
            files[0] += &format!("{plan},{plan},,monthly,,,1\n");
        }
        let (mut n, billed) = (0, day() - Duration::days(1));
        for (many, plan, club, days, amount) in joined {
            for _ in 0..*many {
                n += 1;
                let (starts, currency) = (day() - Duration::days(*days + n), if *club == "C1" { "USD" } else { "EUR" });
                files[1] += &format!("P{n},Member,Number{n},1990-01-02\n");
                files[2] += &format!("M{n},{plan},{club},P{n},active,{starts},,,{billed},{amount},{currency}\n");
            }
        }
        let [plans, people, memberships] = files;
        let folder = folder(&[("clubs", CLUBS), ("plans", &plans), ("people", &people), ("memberships", &memberships)]);
        let done = run_folder(&self.app, &folder, "a move", false, &actor()).await.unwrap();
        assert!(done.counts.iter().all(|c| c.refused == 0), "every row was loaded");
    }

    async fn page(&self) -> Value {
        ok(self.ada.get(PAGE).await)
    }

    /// The draft for a plan at the first club.
    async fn draft(&self, plan: &str) -> Value {
        find(&self.page().await, plan, "Tidewater North")
    }

    async fn publish(&self, who: &Browser, prices: &[&Value]) -> Reply {
        let seen: Vec<Value> = prices.iter().map(|p| json!({ "id": p["id"], "version": p["version"] })).collect();
        who.post(&format!("{PAGE}/publish"), json!({ "prices": seen })).await
    }

    async fn change(&self, who: &Browser, price: &Value, minor: i64) {
        let amount = json!({ "amount_minor": minor, "currency": price["currency"] });
        let path = format!("/v1/content/{}/draft", price["id"].as_str().unwrap());
        ok(who.send("PATCH", &path, price["version"].as_i64(), Some(json!({ "values": { "amount": amount } }))).await);
    }

    async fn id(&self, sql: &'static str, name: &str) -> Uuid {
        sqlx::query_scalar(sql).bind(name).fetch_one(&self.app.pool).await.unwrap()
    }

    async fn number(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.app.pool).await.unwrap()
    }

    /// Looks at a sale at the first club to the first person.
    async fn sale(&self, plan: &str) -> Reply {
        let person = self.id("SELECT id FROM people.person WHERE last_name = $1", "Number1").await;
        let body = json!({
            "plan_id": self.id("SELECT id FROM catalog.plan WHERE name = $1", plan).await,
            "club_id": self.id("SELECT id FROM platform.club WHERE name = $1", "Tidewater North").await,
            "holder_id": person, "payer_id": person, "reason": "Walked in",
        });
        self.ada.post("/v1/memberships/preview", body).await
    }
}

/// The same database for a user who may only do what the running program may.
async fn as_the_program(pool: &PgPool) -> (PgPool, String) {
    let user = format!("harbor_prices_{}", Uuid::now_v7().simple());
    sqlx::query(AssertSqlSafe(format!("CREATE ROLE {user}"))).execute(pool).await.unwrap();
    shape::grant(pool, &user).await;
    let role = format!("SET ROLE {user}");
    let own = PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |connection, _| {
            let role = role.clone();
            Box::pin(async move { sqlx::query(AssertSqlSafe(role)).execute(connection).await.map(drop) })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    (own, user)
}

fn ok(reply: Reply) -> Value {
    assert!(reply.status.is_success(), "{} {}", reply.status, reply.body);
    reply.body
}

fn find(page: &Value, plan: &str, club: &str) -> Value {
    let all = page["prices"].as_array().unwrap();
    all.iter().find(|p| p["plan"] == plan && p["club"] == club).cloned().unwrap_or(Value::Null)
}

fn source(amount: i64, from: &str, members: i64, of: i64) -> Value {
    json!({ "amount_minor": amount, "from": from, "members": members, "of": of })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_price_for_everybody_is_published_with_one_press(pool: PgPool) {
    let m = Moved::new(pool).await;
    m.load(&["Solo"], &[(7, "Solo", "C1", 400, "49.00")]).await;
    let price = m.draft("Solo").await;
    assert_eq!((&price["amount_minor"], &price["currency"], &price["members"]), (&json!(4900), &json!("USD"), &json!(7)));
    assert_eq!(price["source"], source(4900, "most", 7, 7));
    assert_eq!((&price["pay_else"], &price["others"], &price["not_publish"]), (&json!(0), &json!([]), &Value::Null));
    let step = m.page().await["step"].clone();
    assert_eq!(step["text"], "Prices for new members: 0 of 1 published.");
    assert_eq!((&step["done"], &step["without"][0]["plan"]), (&json!(false), &json!("Solo")));
    assert!(step["warning"].as_str().unwrap().ends_with("Still without one: Solo."), "{step}");

    // A draft sells nothing.
    let refused = m.sale("Solo").await;
    assert_eq!((refused.status.as_u16(), &refused.body["type"]), (409, &json!("no_price")), "{}", refused.body);

    let lines = "SELECT sum(hashtext(l::text))::bigint FROM memberships.membership_price_line l";
    let before = m.number(lines).await;
    let after = ok(m.publish(&m.ada, &[&price]).await);
    assert_eq!(after["step"]["text"], "Prices for new members: 1 of 1 published.");
    assert_eq!((&after["step"]["done"], &after["step"]["warning"], &after["prices"]), (&json!(true), &Value::Null, &json!([])));
    assert_eq!(ok(m.sale("Solo").await)["plan_price"]["price_minor"], 4900);
    assert_eq!(m.number(lines).await, before, "members keep the price they came with");
    assert_eq!(m.number("SELECT count(*) FROM catalog.approval").await, 1, "publishing it was the approval");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn of_three_prices_the_newest_members_decide_and_the_rest_is_said(pool: PgPool) {
    let m = Moved::new(pool).await;
    // The very last to join got a price of their own.
    let solo: [Joined<'_>; 4] =
        [(1, "Solo", "C1", 0, "10.00"), (3, "Solo", "C1", 5, "50.00"), (2, "Solo", "C1", 900, "45.00"), (4, "Solo", "C1", 1800, "40.00")];
    let team: [Joined<'_>; 3] = [(2, "Team", "C1", 700, "95.00"), (3, "Team", "C1", 1500, "90.00"), (1, "Team", "C1", 1700, "0.00")];
    m.load(&["Solo", "Team"], &[solo.as_slice(), &team].concat()).await;
    let price = m.draft("Solo").await;
    assert_eq!((&price["amount_minor"], &price["source"]), (&json!(5000), &source(5000, "newest", 3, 4)));
    assert_eq!(price["pay_else"], 7);
    let others: Vec<(i64, i64)> =
        price["others"].as_array().unwrap().iter().map(|o| (o["amount_minor"].as_i64().unwrap(), o["members"].as_i64().unwrap())).collect();
    assert_eq!(others, [(4000, 4), (4500, 2), (1000, 1)]);
    // Nobody is new on this one, so it is what most pay. Somebody who pays nothing is counted and is no example.
    let team = m.draft("Team").await;
    assert_eq!((&team["amount_minor"], &team["source"], &team["pay_else"]), (&json!(9000), &source(9000, "most", 3, 6), &json!(3)));

    // What others pay is always seen against the price as it stands.
    m.change(&m.ada, &price, 4500).await;
    let price = m.draft("Solo").await;
    assert_eq!((&price["pay_else"], &price["others"][0]["amount_minor"], &price["changed_by"]), (&json!(8), &json!(4000), &json!("ada")));
    assert_eq!(price["source"], source(5000, "newest", 3, 4), "where the number came from is still said");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_plan_without_members_is_named_and_not_guessed(pool: PgPool) {
    let m = Moved::new(pool).await;
    m.load(&["Solo", "Trial"], &[(2, "Solo", "C1", 400, "49.00")]).await;
    let page = m.page().await;
    assert_eq!((&page["step"]["total"], page["prices"].as_array().unwrap().len(), &page["no_members"]), (&json!(1), 1, &json!(["Trial"])));
    assert_eq!(m.number("SELECT count(*) FROM catalog.draft").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn each_club_has_a_price_in_its_own_currency(pool: PgPool) {
    let m = Moved::new(pool).await;
    m.load(&["Solo"], &[(3, "Solo", "C1", 400, "49.00"), (2, "Solo", "C2", 400, "45.00")]).await;
    let page = m.page().await;
    let (north, quay) = (find(&page, "Solo", "Tidewater North"), find(&page, "Solo", "Tidewater Quay"));
    assert_eq!((&north["amount_minor"], &north["currency"], &north["pay_else"]), (&json!(4900), &json!("USD"), &json!(0)));
    assert_eq!((&quay["amount_minor"], &quay["currency"], &quay["members"]), (&json!(4500), &json!("EUR"), &json!(2)));
    let club = m.id("SELECT id FROM platform.club WHERE name = $1", "Tidewater Quay").await;
    ok(m.publish(&m.ben, &[&north]).await);
    let step = ok(m.ada.get(&format!("{PAGE}/step")).await);
    assert_eq!(step["text"], "Prices for new members: 1 of 2 published.");
    assert!(step["warning"].as_str().unwrap().ends_with("Solo at Tidewater Quay."), "{step}");
    assert_eq!(ok(m.ada.get(&format!("{PAGE}/step?club_id={club}")).await)["text"], "Prices for new members: 0 of 1 published.");

    // Somebody at one club sees and publishes the prices of that club and no other.
    let cam = Browser::staff(&m.app, "cam@example.com", &[("Content approver", Some(vec![club]))]).await;
    let theirs = ok(cam.get(PAGE).await);
    assert_eq!((&theirs["step"]["total"], theirs["prices"].as_array().unwrap().len()), (&json!(1), 1));
    let north = m.id("SELECT id FROM platform.club WHERE name = $1", "Tidewater North").await;
    assert_eq!(cam.get(&format!("{PAGE}?club_id={north}")).await.status, 404);
    ok(m.publish(&cam, &[&quay]).await);
    assert_eq!(m.page().await["step"]["done"], true);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_import_leaves_what_people_decided(pool: PgPool) {
    let m = Moved::new(pool).await;
    let plans = ["Alone", "Changed", "Dropped", "Out"];
    let at = |amount: &'static str| plans.map(|p| (3, p, "C1", 400, amount));
    m.load(&plans, &at("49.00")).await;
    m.change(&m.ada, &m.draft("Changed").await, 5500).await;
    let dropped = m.draft("Dropped").await;
    ok(m.ada.send("DELETE", &format!("/v1/content/{}/draft", dropped["id"].as_str().unwrap()), dropped["version"].as_i64(), None).await);
    ok(m.publish(&m.ada, &[&m.draft("Out").await]).await);
    let old = m.draft("Alone").await;

    m.load(&plans, &at("52.00")).await;
    let page = m.page().await;
    let price = |plan: &str| find(&page, plan, "Tidewater North")["amount_minor"].clone();
    assert_eq!(price("Alone"), 5200, "nobody had touched it");
    assert_eq!(price("Changed"), 5500, "somebody had");
    assert_eq!((price("Dropped"), price("Out")), (Value::Null, Value::Null));
    assert_eq!(page["no_draft"][0]["plan"], "Dropped");
    assert_eq!(m.number("SELECT count(*) FROM catalog.version WHERE body ->> 'product' IS NOT NULL").await, 1);
    assert_eq!(ok(m.sale("Out").await)["plan_price"]["price_minor"], 4900, "a published price stays");
    assert_eq!(page["step"]["text"], "Prices for new members: 1 of 4 published.");

    // Loaded once more with nothing new, not even the version of a draft moves.
    let version = |page: &Value| find(page, "Alone", "Tidewater North")["version"].clone();
    m.load(&plans, &at("52.00")).await;
    assert_eq!(version(&m.page().await), version(&page));

    // What was on a screen before the import is not published by somebody who has not seen the new number.
    assert_eq!(m.publish(&m.ben, &[&old]).await.status, 412);
    // Who changed a price needs somebody else, and then nothing of the set goes out.
    let both = [m.draft("Alone").await, m.draft("Changed").await];
    let refused = m.publish(&m.ada, &[&both[0], &both[1]]).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert_eq!(m.page().await["step"]["published"], 1);
    let after = ok(m.publish(&m.ben, &[&both[0], &both[1]]).await);
    assert_eq!((&after["step"]["published"], &after["step"]["done"]), (&json!(3), &json!(true)));

    // The log answers who set a price, to what and where, and which lines belong together.
    let line = "SELECT count(*) FROM platform.audit_log l JOIN platform.audit_log w ON w.action = 'prices.published_together' AND w.after ->> 'part_of' = l.after ->> 'part_of'
         WHERE l.action = 'content.published' AND l.after ->> 'amount_minor' = '5500' AND l.after ->> 'currency' = 'USD' AND l.after ->> 'club_id' IS NOT NULL
           AND l.actor ->> 'name' = 'ben' AND w.after ->> 'count' = '2'";
    assert_eq!(m.number(line).await, 1);
    let drafts = "SELECT count(*) FROM platform.audit_log l JOIN platform.import_batch b ON b.id::text = l.after ->> 'part_of' WHERE l.action = 'price.taken_from_members'";
    assert_eq!(m.number(drafts).await, 5, "four written, and one that got a new number");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_written_by_hand_takes_the_place_of_the_drafts(pool: PgPool) {
    let (own, user) = as_the_program(&pool).await;
    let m = Moved::new(own.clone()).await;
    m.load(&["Solo"], &[(3, "Solo", "C1", 400, "49.00")]).await;
    let plan = m.id("SELECT id FROM catalog.plan WHERE name = $1", "Solo").await;
    let club = m.id("SELECT id FROM platform.club WHERE name = $1", "Tidewater North").await;
    let values = json!({ "product": plan, "amount": { "amount_minor": 6000, "currency": "USD" }, "clubs": [club] });
    let made = ok(m.ada.post("/v1/content", json!({ "kind": "price", "values": values })).await);
    let path = format!("/v1/content/{}", made["id"].as_str().unwrap());
    ok(m.ben.send("POST", &format!("{path}/answer"), Some(1), Some(json!({ "approved": true }))).await);
    ok(m.ben.send("POST", &format!("{path}/publish"), Some(1), Some(json!({}))).await);
    assert_eq!(m.number("SELECT count(*) FROM catalog.draft").await, 0, "nobody needs it any more");
    m.load(&["Solo"], &[(3, "Solo", "C1", 400, "49.00")]).await;
    assert_eq!(m.number("SELECT count(*) FROM catalog.draft").await, 0);
    assert_eq!(ok(m.sale("Solo").await)["plan_price"]["price_minor"], 6000);

    own.close().await;
    for sql in [format!("DROP OWNED BY {user}"), format!("DROP ROLE {user}")] {
        sqlx::query(AssertSqlSafe(sql)).execute(&pool).await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_names_the_plans_without_a_price_and_never_stops_for_them(pool: PgPool) {
    let m = Moved::new(pool).await;
    m.load(&["Solo", "Duo"], &[(3, "Solo", "C1", 10, "49.00"), (2, "Duo", "C1", 10, "79.00"), (2, "Duo", "C2", 10, "70.00")]).await;
    let club = m.id("SELECT id FROM platform.club WHERE name = $1", "Tidewater North").await;
    let choice = json!({ "name": "Tidewater North", "club_id": club, "size": "small", "switch_on": day() + Duration::days(30), "billing_day": 1 });
    let id = ok(m.ada.post("/v1/moves", choice).await)["id"].as_str().unwrap().to_string();
    let steps = async || {
        let all = ok(m.ada.get(&format!("/v1/moves/{id}")).await)["steps"].clone();
        let one = |key: &str| all.as_array().unwrap().iter().find(|s| s["key"] == key).unwrap().clone();
        (one("prices"), one("switch"))
    };

    let (prices, switch) = steps().await;
    assert_ne!(prices["state"], "done");
    assert_eq!(prices["evidence"], "0 of 2 published. Members who came along keep their own price.", "the other club has a move of its own");
    let told = switch["warnings"][0].as_str().unwrap();
    assert!(told.contains("Solo") && told.contains("Duo"), "{told}");
    assert!(!switch["in_the_way"].to_string().contains("published price"), "{switch}");

    let solo = m.draft("Solo").await;
    ok(m.publish(&m.ada, &[&solo]).await);
    let (prices, switch) = steps().await;
    assert_eq!(prices["evidence"], "1 of 2 published. Members who came along keep their own price.");
    assert!(!switch["warnings"][0].as_str().unwrap().contains("Solo"), "{switch}");

    let duo = m.draft("Duo").await;
    ok(m.publish(&m.ada, &[&duo]).await);
    let (prices, switch) = steps().await;
    assert_eq!((&prices["state"], &switch["warnings"]), (&json!("done"), &json!([])));
}
