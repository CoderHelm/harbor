//! Packs of sessions: sold and given back at the desk, used for classes, put right by a person, and never given out twice.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::collections::HashSet;

use chrono::{Days, NaiveDate};
use common::desk::{ALLOWED, Place, id, person, place_in, shop};
use common::{Browser, Client, Reply, with_key, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at};
use uuid::Uuid;

const MANAGER: &[&str] = &["schedule.read", "schedule.write", "bookings.write", "billing.refund", "billing.read", "export.read"];

/// A club that sells ten classes for 200.00 with 10 percent tax, and a town where the classes are.
struct Shop {
    p: Place,
    town: Town,
    /// Good at every club for ninety days, and good only where it is sold.
    ten: Uuid,
    five: Uuid,
    towel: Uuid,
}

async fn staff(p: &Place, name: &str) -> Client {
    let email = format!("{name}@example.com");
    harbor::auth::sign_in_link(&p.app.pool, &email, name).await.unwrap();
    let it = Browser::staff(&p.app, &email, &[("Administrator", None)]).await;
    Client::new(&p.app).with("cookie", &format!("harbor={}", it.token())).with("x-harbor-request", "1")
}

fn with_version(who: &Client, version: i64) -> Client {
    Client { app: who.app.clone(), headers: who.headers.clone() }.with("if-match", &format!("\"{version}\""))
}

/// Written by one, approved by another, and published.
async fn out(by: &Client, other: &Client, kind: &str, values: Value) -> Uuid {
    let ok = |r: Reply| {
        assert!(r.status.is_success(), "{} {}", r.status, r.body);
        r.body
    };
    let it = id(&ok(by.send("POST", "/v1/content", Some(json!({ "kind": kind, "values": values }))).await));
    let version = async || ok(by.get(&format!("/v1/content/{it}")).await)["draft"]["version"].as_i64().unwrap();
    ok(with_version(other, version().await).send("POST", &format!("/v1/content/{it}/answer"), Some(json!({ "approved": true }))).await);
    ok(with_version(by, version().await).send("POST", &format!("/v1/content/{it}/publish"), Some(json!({ "starts_on": null }))).await);
    it
}

impl Shop {
    async fn open(pool: PgPool) -> Shop {
        let town = Town::new(pool).await;
        let mut p = place_in(town.app.clone()).await;
        let allowed: Vec<&str> = ALLOWED.iter().chain(MANAGER).copied().collect();
        p.staff = with_person(&p.app, &allowed).await;
        for sql in [
            "INSERT INTO billing.ledger_account VALUES ('lessons', 'Lessons', 'income') ON CONFLICT DO NOTHING",
            "INSERT INTO billing.club_ledger (club_id, code, name, export_code) SELECT id, 'lessons', 'Lessons', '4100' FROM platform.club",
            "INSERT INTO billing.tax_category (club_id, code, name) SELECT id, 'services', 'Services' FROM platform.club",
            "INSERT INTO billing.tax_rate (id, club_id, category, name, rate_ppm, starts_on) SELECT gen_random_uuid(), id, 'services', 'State', 100000, '2020-01-01' FROM platform.club",
        ] {
            sqlx::query(sql).execute(&p.app.pool).await.unwrap();
        }
        let (ada, ben) = (staff(&p, "Rosa").await, staff(&p, "Tom").await);
        let ten = out(&ada, &ben, "pack", json!({ "name": "Ten classes", "sessions": 10, "good_for_days": 90 })).await;
        let five = out(&ada, &ben, "pack", json!({ "name": "Five here", "sessions": 5, "clubs": [p.club] })).await;
        for (product, amount) in [(ten, 20_000), (five, 11_000)] {
            out(&ada, &ben, "price", json!({ "product": product, "amount": { "amount_minor": amount, "currency": "USD" } })).await;
        }
        out(&ada, &ben, "account_map", json!({ "name": "Lessons", "account": "lessons", "tax": "services", "kinds": ["pack"] })).await;
        let item = json!({ "club_id": p.club, "name": "Towel", "barcodes": ["BC-1"], "price_minor": 500, "product_id": shop(&p.app.pool, 80_000).await, "counted": true, "on_hand": 10 });
        let towel = id(&p.made("/v1/stock", item).await);
        p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
        Shop { p, town, ten, five, towel }
    }
    async fn covers(&self) {
        for product in [self.ten, self.five] {
            let r = self.p.staff.send("PUT", &format!("/v1/schedule/pack-covers/{product}"), Some(json!({ "good_for": "classes" }))).await;
            assert_eq!(r.status, 200, "{}", r.body);
        }
    }
    fn cart(&self, lines: Value, payments: Value) -> Value {
        json!({ "club_id": self.p.club, "point_id": self.p.desk, "person_id": self.p.ada, "lines": lines, "payments": payments })
    }
    /// Sells Ada ten classes for cash.
    async fn sold(&self) -> Value {
        self.p.made("/v1/desk/sales", self.cart(json!([line(self.ten, 20_000)]), cash(22_000))).await
    }
    async fn on(&self, code: &str) -> i64 {
        sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE ledger_code = $1")
            .bind(code)
            .fetch_one(&self.p.app.pool)
            .await
            .unwrap()
    }
    async fn number(&self, sql: &'static str) -> i64 {
        self.p.one(sql).await
    }
    async fn pack(&self, pack: &Value) -> Value {
        let r = self.p.staff.get(&format!("/v1/packs/{}", pack.as_str().unwrap())).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }
    async fn book(&self, session: &Value, person: Uuid) -> Reply {
        self.p.post("/v1/bookings", json!({ "session_id": session["id"], "person_id": person })).await
    }
    async fn fix(&self, who: &Client, pack: &Value, version: &Value, body: Value) -> Reply {
        with_version(who, version.as_i64().unwrap())
            .with("idempotency-key", &Uuid::now_v7().to_string())
            .send("POST", &format!("/v1/packs/{}/adjustments", pack.as_str().unwrap()), Some(body))
            .await
    }
    /// Every pack is what its lines come to, every entry balances, and every sale is what its lines come to.
    async fn adds_up(&self) {
        for sql in [
            "SELECT count(*) FROM bookings.pack p WHERE (sessions, used) IS DISTINCT FROM (SELECT (sum(sessions)::int, sum(used)::int) FROM bookings.pack_line WHERE pack_id = p.id)",
            "SELECT count(*) FROM bookings.pack p WHERE used <> (SELECT count(*) FROM bookings.booking WHERE pack_id = p.id AND pack_used) AND source <> 'before'",
            "SELECT count(*) FROM (SELECT txn_id FROM billing.ledger_entry GROUP BY txn_id, currency HAVING sum(amount_minor) <> 0) x",
            "SELECT count(*) FROM desk.sale s WHERE kind <> 'payment' AND (net_minor, tax_minor) IS DISTINCT FROM (SELECT (sum(quantity * unit_minor - off_minor)::bigint, sum(tax_minor)::bigint) FROM desk.sale_line WHERE sale_id = s.id)",
        ] {
            assert_eq!(self.number(sql).await, 0, "{sql}");
        }
    }
}

fn line(product: Uuid, unit: i64) -> Value {
    json!({ "product_id": product, "quantity": 1, "unit_minor": unit })
}
fn cash(n: i64) -> Value {
    json!([{ "method": "cash", "amount_minor": n }])
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_pack_and_a_towel_in_one_sale_paid_two_ways(pool: PgPool) {
    let s = Shop::open(pool).await;
    let shelf = format!("/v1/desk/packs?club_id={}&person_id={}", s.p.club, s.p.ada);
    // Until somebody says what it is for, it is shown with what is missing and cannot be sold.
    let shown = s.p.staff.get(&shelf).await.body;
    assert!(shown[0]["not_yet"].as_str().unwrap().contains("Choose in the settings"), "{shown}");
    assert_eq!(s.p.post("/v1/desk/sales", s.cart(json!([line(s.ten, 20_000)]), cash(22_000))).await.status, 409);
    s.covers().await;
    let shown = s.p.staff.get(&shelf).await.body;
    let ten = shown.as_array().unwrap().iter().find(|x| x["product_id"] == json!(s.ten)).unwrap();
    assert_eq!(
        (&ten["unit_minor"], &ten["tax_minor"], &ten["total_minor"], &ten["sessions"], &ten["good_for"], &ten["not_yet"]),
        (&json!(20_000), &json!(2_000), &json!(22_000), &json!(10), &json!("Classes"), &Value::Null)
    );

    let towel = json!({ "item_id": s.towel, "quantity": 1, "unit_minor": 500 });
    let pays = json!([{ "method": "cash", "amount_minor": 12_540 }, { "method": "on_account", "amount_minor": 10_000, "payer_id": s.p.ada }]);
    let made = s.p.made("/v1/desk/sales", s.cart(json!([towel, line(s.ten, 20_000)]), pays)).await;
    assert_eq!((&made["net_minor"], &made["tax_minor"], &made["total_minor"]), (&json!(20_500), &json!(2_040), &json!(22_540)));
    let sold = made["lines"].as_array().unwrap().iter().find(|l| l["product_id"] == json!(s.ten)).unwrap();
    assert_eq!((&sold["name"], &sold["pack_sessions"], &sold["pack_used"], &sold["item_id"]), (&json!("Ten classes"), &json!(10), &json!(0), &Value::Null));
    assert_eq!((s.on("lessons").await, s.on("desk_sales").await, s.on("tax").await), (-20_000, -500, -2_040));
    // The release before reads an item in every line. A pack's is on no shelf, and only what knows packs takes one back.
    let items: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE i.retired_at IS NOT NULL AND NOT i.counted), (SELECT count(*) FROM desk.item_club c WHERE c.item_id = $1)
         FROM desk.sale_line l JOIN desk.item i ON i.id = l.item_id WHERE l.product_id = $1",
    )
    .bind(s.ten)
    .fetch_one(&s.p.app.pool)
    .await
    .unwrap();
    assert_eq!(items, (1, 1, 0));
    let old = "INSERT INTO desk.sale_line (id, sale_id, item_id, name, quantity, unit_minor, tax_minor, returns_line_id) SELECT gen_random_uuid(), sale_id, item_id, name, 1, unit_minor, tax_minor, id FROM desk.sale_line WHERE product_id = $1";
    let refused = sqlx::query(old).bind(s.ten).execute(&s.p.app.pool).await.unwrap_err();
    assert_eq!(refused.as_database_error().and_then(|e| e.constraint()), Some("return_is_alike"));

    let pack = s.pack(&sold["pack_id"]).await;
    let today: NaiveDate = pack["pack"]["bought_on"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        (&pack["pack"]["left"], &pack["pack"]["ends_on"], &pack["pack"]["sale_id"], &pack["pack"]["every_club"], &pack["lines"][0]["kind"]),
        (&json!(10), &json!(today + Days::new(90)), &made["id"], &json!(true), &json!("bought"))
    );
    assert_eq!(s.town.events("pack.bought").await.len(), 1);
    // It is in the list of sales, on the receipt and at the desk.
    let card = s.p.staff.get(&format!("/v1/desk/people/{}?club_id={}", s.p.ada, s.p.club)).await.body;
    assert_eq!(card["packs"][0]["name"], "Ten classes", "{card}");
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_without_a_pack_posts_as_it_always_did(pool: PgPool) {
    let s = Shop::open(pool).await;
    let towel = json!([{ "item_id": s.towel, "quantity": 2, "unit_minor": 500 }]);
    let made = s.p.made("/v1/desk/sales", s.cart(towel, cash(1_080))).await;
    let posted = async || {
        let rows: Vec<(String, i64, String)> =
            sqlx::query_as("SELECT ledger_code, amount_minor, memo FROM billing.ledger_entry ORDER BY id").fetch_all(&s.p.app.pool).await.unwrap();
        rows.into_iter().map(|(c, n, m)| format!("{c} {n} {m}")).collect::<Vec<_>>()
    };
    assert_eq!(posted().await, ["undeposited 1080 Desk sale", "desk_sales -1000 Desk sale", "tax -80 Desk sale"]);
    let back = json!({ "point_id": s.p.desk, "reason": "Wrong colour", "lines": [{ "line_id": made["lines"][0]["id"], "quantity": 1, "to_shelf": true }], "payments": cash(540) });
    s.p.made(&format!("/v1/desk/sales/{}/returns", id(&made)), back).await;
    assert_eq!(posted().await[3..], ["undeposited -540 Desk return", "desk_sales 500 Desk return", "tax 40 Desk return"]);
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_same_sale_sent_twice_makes_one_pack(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let cart = s.cart(json!([line(s.ten, 20_000)]), cash(22_000));
    let send = |cart: Value| {
        let c = Client { app: s.p.app.clone(), headers: s.p.staff.headers.clone() }.with("idempotency-key", "till 1");
        async move { c.send("POST", "/v1/desk/sales", Some(cart)).await }
    };
    let (one, two) = tokio::join!(send(cart.clone()), send(cart.clone()));
    let three = send(cart).await;
    assert_eq!(one.status, 201, "{}", one.body);
    for again in [two, three] {
        assert_eq!(again.body, one.body);
    }
    assert_eq!((s.number("SELECT count(*) FROM bookings.pack").await, s.number("SELECT count(*) FROM desk.sale").await), (1, 1));
    // Two on two lines are two packs.
    s.p.made("/v1/desk/sales", s.cart(json!([line(s.ten, 20_000), line(s.ten, 20_000)]), cash(44_000))).await;
    assert_eq!(s.number("SELECT count(*) FROM bookings.pack").await, 3);
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_may_sell_a_pack_and_to_whom(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let ask = |lines: Value, n: i64| s.cart(lines, cash(n));
    let refused = async |body: Value, status: u16, says: &str| {
        let r = s.p.post("/v1/desk/sales", body).await;
        assert!(r.status == status && r.body["detail"].as_str().unwrap().contains(says), "{} {}", r.status, r.body);
    };
    let key = with_key(&s.p.app, &["desk.use", "people.read"]).await.with("idempotency-key", "key 1");
    assert_eq!(key.send("POST", "/v1/desk/sales", Some(ask(json!([line(s.ten, 20_000)]), 22_000))).await.status, 403, "a key sells no pack");
    let mut nobody = ask(json!([line(s.ten, 20_000)]), 22_000);
    nobody["person_id"] = Value::Null;
    refused(nobody, 422, "Choose who the pack is for").await;
    refused(ask(json!([line(s.ten, 19_000)]), 20_900), 409, "now costs 200.00 USD").await;
    refused(ask(json!([{ "product_id": s.ten, "quantity": 2, "unit_minor": 20_000 }]), 44_000), 422, "line of its own").await;
    refused(ask(json!([line(Uuid::now_v7(), 20_000)]), 22_000), 409, "does not sell that pack").await;
    refused(ask(json!([{ "product_id": s.ten, "item_id": s.towel, "quantity": 1, "unit_minor": 500 }]), 540), 422, "an item or a pack").await;
    let mut there = ask(json!([line(s.five, 11_000)]), 12_100);
    there["club_id"] = json!(s.p.other_club);
    there["point_id"] = Value::Null;
    refused(there, 409, "does not sell that pack").await;

    // Less than the price takes a reason, and somebody who may go against the terms.
    let less = |why: Value| json!([{ "product_id": s.ten, "quantity": 1, "unit_minor": 20_000, "off_minor": 5_000, "off_reason": why }]);
    refused(ask(less(Value::Null), 16_500), 422, "Give a reason").await;
    let desk = with_person(&s.p.app, &["desk.use", "people.read", "bookings.write"]).await.with("idempotency-key", "desk 1");
    assert_eq!(desk.send("POST", "/v1/desk/sales", Some(ask(less(json!("Opening week")), 16_500))).await.status, 403);
    // Somebody of another club is nobody here.
    let far = person(&s.p.app.pool, s.p.other_club, "Una", "1990-01-01").await;
    let name = "Only North";
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ($1, '{desk.use,people.read}')").bind(name).execute(&s.p.app.pool).await.unwrap();
    let here = Browser::staff(&s.p.app, "north@example.com", &[(name, Some(vec![s.p.club]))]).await;
    let here = Client::new(&s.p.app).with("cookie", &format!("harbor={}", here.token())).with("x-harbor-request", "1").with("idempotency-key", "north 1");
    let mut hers = ask(json!([line(s.ten, 20_000)]), 22_000);
    hers["person_id"] = json!(far);
    assert_eq!(here.send("POST", "/v1/desk/sales", Some(hers)).await.status, 404);

    assert_eq!(
        (s.number("SELECT count(*) FROM bookings.pack").await, s.number("SELECT count(*) FROM desk.sale").await),
        (0, 0),
        "a refused sale leaves nothing"
    );
    let made = s.p.made("/v1/desk/sales", ask(less(json!("Opening week")), 16_500)).await;
    assert_eq!((&made["net_minor"], &made["tax_minor"], &made["lines"][0]["off_reason"]), (&json!(15_000), &json!(1_500), &json!("Opening week")));
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_that_fails_leaves_nothing_behind(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let break_it = "CREATE FUNCTION public.no() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'not today'; END $$;
        CREATE TRIGGER no BEFORE INSERT ON bookings.pack_line FOR EACH ROW EXECUTE FUNCTION public.no()";
    sqlx::raw_sql(break_it).execute(&s.p.app.pool).await.unwrap();
    let cart = s.cart(json!([{ "item_id": s.towel, "quantity": 1, "unit_minor": 500 }, line(s.ten, 20_000)]), cash(22_540));
    assert_eq!(s.p.post("/v1/desk/sales", cart).await.status, 500);
    for sql in [
        "SELECT count(*) FROM desk.sale",
        "SELECT count(*) FROM desk.sale_payment",
        "SELECT count(*) FROM desk.stock_movement WHERE kind = 'sale'",
        "SELECT count(*) FROM bookings.pack",
        "SELECT count(*) FROM billing.ledger_entry",
        "SELECT count(*) FROM platform.outbox_event WHERE type IN ('sale.made', 'pack.bought')",
    ] {
        assert_eq!(s.number(sql).await, 0, "{sql}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_pack_comes_back_once_for_what_a_person_decides(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let made = s.sold().await;
    let (pack, sold) = (made["lines"][0]["pack_id"].clone(), made["lines"][0]["id"].clone());
    let class = s.town.add(&at(3, "18:00"), json!({})).await;
    let booked = s.book(&class, s.p.ada).await;
    assert_eq!((booked.status.as_u16(), &booked.body["pack"]), (201, &json!("Ten classes")), "{}", booked.body);

    let path = format!("/v1/desk/sales/{}/returns", id(&made));
    let back = |amount: Value, used: Value, pays: i64| {
        let line = json!({ "line_id": sold, "quantity": 1, "amount_minor": amount, "used": used });
        s.p.post(&path, json!({ "point_id": s.p.desk, "reason": "Moving away", "lines": [line], "payments": if pays == 0 { json!([]) } else { cash(pays) } }))
    };
    let says =
        |r: Reply, status: u16, words: &str| assert!(r.status == status && r.body["detail"].as_str().unwrap().contains(words), "{} {}", r.status, r.body);
    says(back(json!(null), json!(1), 22_000).await, 422, "Decide how much");
    says(back(json!(20_001), json!(1), 22_001).await, 422, "Give back between nothing");
    says(back(json!(15_000), json!(null), 16_500).await, 422, "1 of 10 sessions of Ten classes are used");
    says(back(json!(15_000), json!(0), 16_500).await, 409, "1 of 10 sessions");
    says(back(json!(15_000), json!(1), 16_500).await, 409, "still pays for Row on");
    s.town.went_by(&class).await;

    // Two at the same moment: the money is given back once.
    let (one, two) = tokio::join!(back(json!(15_000), json!(1), 16_500), back(json!(15_000), json!(1), 16_500));
    let codes = HashSet::from([one.status.as_u16(), two.status.as_u16()]);
    assert_eq!(codes, HashSet::from([201, 409]), "{} {}", one.body, two.body);
    let returned = if one.status == 201 { one.body } else { two.body };
    assert_eq!((&returned["net_minor"], &returned["tax_minor"], &returned["total_minor"]), (&json!(15_000), &json!(1_500), &json!(16_500)));
    let l = &returned["lines"][0];
    assert_eq!((&l["unit_minor"], &l["off_minor"], &l["off_reason"]), (&json!(20_000), &json!(5_000), &json!("Moving away")));
    assert_eq!((s.on("lessons").await, s.on("tax").await, s.on("undeposited").await), (-5_000, -500, 5_500));

    let now = s.pack(&pack).await;
    assert_eq!(
        (&now["pack"]["state"], &now["pack"]["used"], &now["lines"][0]["kind"], &now["lines"][0]["reason"]),
        (&json!("ended"), &json!(1), &json!("returned"), &json!("Moving away"))
    );
    assert_eq!(s.town.events("pack.returned").await.len(), 1);
    let next = s.town.add(&at(4, "18:00"), json!({})).await;
    assert_eq!(s.book(&next, s.p.ada).await.status, 422, "it pays for nothing any more");
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_session_goes_to_one_of_two_bookings(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let pack = s.sold().await["lines"][0]["pack_id"].clone();
    let r = s.fix(&s.p.staff, &pack, &json!(1), json!({ "sessions": -9, "reason": "Nine were used on paper" })).await;
    assert_eq!((r.status.as_u16(), &r.body["pack"]["left"]), (200, &json!(1)), "{}", r.body);
    let (a, b) = (s.town.add(&at(3, "08:00"), json!({})).await, s.town.add(&at(3, "18:00"), json!({})).await);
    let (one, two) = tokio::join!(s.book(&a, s.p.ada), s.book(&b, s.p.ada));
    let mut codes = [one.status.as_u16(), two.status.as_u16()];
    codes.sort_unstable();
    assert!(codes[0] == 201 && codes[1] >= 409, "{} {}", one.body, two.body);
    let now = s.pack(&pack).await;
    assert_eq!((&now["pack"]["left"], &now["pack"]["state"]), (&json!(0), &json!("used_up")));
    assert_eq!(s.town.events("pack.used_up").await.len(), 1);
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_pack_that_ends_first_pays_where_it_is_good(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let ten = s.sold().await["lines"][0]["pack_id"].clone();
    let five = s.p.made("/v1/desk/sales", s.cart(json!([line(s.five, 11_000)]), cash(12_100))).await["lines"][0]["pack_id"].clone();
    let sooner = common::day() + Days::new(30);
    assert_eq!(s.fix(&s.p.staff, &five, &json!(1), json!({ "ends_on": sooner, "reason": "As agreed" })).await.status, 200);
    // The class is at a third club, where only the pack for every club is good.
    let class = s.town.add(&at(3, "18:00"), json!({})).await;
    let check = async |club: &str| {
        s.p.one::<i64>("SELECT 1::bigint").await;
        sqlx::query("UPDATE bookings.session SET club_id = $1::uuid, space_id = NULL").bind(club).execute(&s.p.app.pool).await.unwrap();
        s.p.staff.get(&format!("/v1/bookings/check?session_id={}&person_id={}", class["id"].as_str().unwrap(), s.p.ada)).await.body["pack"]["id"].clone()
    };
    assert_eq!(check(&s.town.club.to_string()).await, ten);
    assert_eq!(check(&s.p.club.to_string()).await, five);
    // Leo is in no household with Ada, so her packs are not his.
    let r = s.p.staff.get(&format!("/v1/bookings/check?session_id={}&person_id={}", class["id"].as_str().unwrap(), s.p.leo)).await.body;
    assert_eq!(r["pack"], Value::Null, "{r}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_manager_puts_a_pack_right_and_nobody_else(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let pack = s.sold().await["lines"][0]["pack_id"].clone();
    let class = s.town.add(&at(3, "18:00"), json!({})).await;
    assert_eq!(s.book(&class, s.p.ada).await.status, 201);
    let v = |body: &Value| body["pack"]["version"].clone();
    let now = s.pack(&pack).await;
    assert_eq!(now["may_adjust"], true);

    let more = json!({ "sessions": 2, "reason": "Two classes were called off" });
    let desk = with_person(&s.p.app, &["desk.use", "people.read", "schedule.read", "bookings.write"]).await;
    let r = s.fix(&desk, &pack, &v(&now), more.clone()).await;
    assert_eq!((r.status.as_u16(), &r.body["detail"]), (403, &json!("A manager can change this.")));
    assert_eq!(desk.get(&format!("/v1/packs/{}", pack.as_str().unwrap())).await.body["may_adjust"], false);
    let every: Vec<&str> = harbor::auth::PERMISSIONS.to_vec();
    assert_eq!(s.fix(&with_key(&s.p.app, &every).await, &pack, &v(&now), more.clone()).await.status, 403, "never a key");

    let r = s.fix(&s.p.staff, &pack, &v(&now), more.clone()).await;
    assert_eq!((r.status.as_u16(), &r.body["pack"]["sessions"], &r.body["pack"]["used"]), (200, &json!(12), &json!(1)), "{}", r.body);
    assert_eq!(s.fix(&s.p.staff, &pack, &v(&now), more).await.status, 412, "somebody looked at the pack before that");
    let now = r.body;
    let refused = async |body: Value, status: u16, says: &str| {
        let r = s.fix(&s.p.staff, &pack, &v(&now), body).await;
        assert!(r.status == status && r.body["detail"].as_str().unwrap().contains(says), "{} {}", r.status, r.body);
    };
    refused(json!({ "sessions": -12, "reason": "x" }), 422, "1 of its sessions are used").await;
    refused(json!({ "sessions": 1, "reason": "  " }), 422, "").await;
    refused(json!({ "reason": "x" }), 422, "Nothing would change").await;
    refused(json!({ "ends_on": "2020-01-31", "reason": "x" }), 422, "today or a later day").await;
    let r = s.fix(&s.p.staff, &pack, &v(&now), json!({ "sessions": -1, "ends_on": "", "reason": "Agreed by phone" })).await;
    assert_eq!((&r.body["pack"]["sessions"], &r.body["pack"]["ends_on"]), (&json!(11), &Value::Null), "{}", r.body);
    let r = s.fix(&s.p.staff, &pack, &v(&r.body), json!({ "end": true, "reason": "Asked for it" })).await;
    assert_eq!((&r.body["pack"]["state"], &r.body["may_adjust"]), (&json!("ended"), &json!(false)));
    let kinds: Vec<&str> = r.body["lines"].as_array().unwrap().iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["ended", "end_moved", "taken_away", "added", "taken", "bought"]);
    assert_eq!(s.number("SELECT count(*) FROM platform.audit_log WHERE action = 'pack.corrected'").await, 3);
    assert_eq!(s.town.events("pack.corrected").await.len(), 3);
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_the_club_cancels_gives_the_session_back_after_the_last_day_too(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let pack = s.sold().await["lines"][0]["pack_id"].clone();
    let class = s.town.add(&at(3, "18:00"), json!({})).await;
    assert_eq!(s.book(&class, s.p.ada).await.status, 201);
    sqlx::query("UPDATE bookings.pack SET expires_on = current_date - 3").execute(&s.p.app.pool).await.unwrap();
    s.town.made(&format!("/v1/schedule/sessions/{}/cancel", class["id"].as_str().unwrap()), json!({ "reason": "Flood" })).await;
    let now = s.pack(&pack).await;
    assert_eq!((&now["pack"]["left"], &now["pack"]["state"]), (&json!(10), &json!("past")), "its last day is not moved by itself");
    assert_eq!((&now["lines"][0]["kind"], &now["lines"][0]["class"]), (&json!("given_back"), &json!("Row")));
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn numbers_and_lines_cannot_part(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    s.sold().await;
    for sql in [
        "UPDATE bookings.pack SET used = 3",
        "UPDATE bookings.pack SET sessions = 12",
        "UPDATE bookings.pack_line SET sessions = 9",
        "DELETE FROM bookings.pack_line",
        "INSERT INTO bookings.pack_line (pack_id, kind, sessions, reason, actor) SELECT id, 'added', 2, 'x', '{}' FROM bookings.pack",
        "UPDATE bookings.pack SET source = 'import', sale_line_id = NULL; INSERT INTO desk.sale_line (id, sale_id, product_id, income, name, quantity, unit_minor, tax_minor) SELECT gen_random_uuid(), id, (SELECT product_id FROM bookings.pack), 'lessons', 'x', 1, 0, 0 FROM desk.sale",
    ] {
        assert!(s.town.sql(sql).await.is_err(), "{sql}");
    }
    s.adds_up().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_history_stays_whole_when_a_booking_is_erased(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let pack = s.sold().await["lines"][0]["pack_id"].clone();
    let class = s.town.add(&at(3, "18:00"), json!({})).await;
    assert_eq!(s.book(&class, s.p.ada).await.status, 201);
    s.town.sql("DELETE FROM bookings.booking WHERE pack_id IS NOT NULL").await.unwrap();
    let now = s.pack(&pack).await;
    assert_eq!((&now["pack"]["used"], &now["pack"]["left"]), (&json!(1), &json!(9)));
    let line = &now["lines"][0];
    assert_eq!((&line["kind"], &line["booking_id"], &line["class"], &line["used_by"]), (&json!("taken"), &json!(null), &json!(null), &json!(null)));
    let unnamed =
        "INSERT INTO bookings.pack_line (pack_id, kind, used, actor) SELECT id, 'given_back', -1, '{}' FROM bookings.pack; UPDATE bookings.pack SET used = 0";
    assert!(s.town.sql(unnamed).await.is_err(), "a new line names its booking");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_is_told_once_before_a_pack_ends(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    s.sold().await;
    let look = async || {
        harbor::schedule::packs::warn_of_end(&s.p.app, None).await.unwrap();
        s.town.events("pack.ends_soon").await.len()
    };
    assert_eq!(look().await, 0, "it has ninety days");
    sqlx::query("UPDATE bookings.pack SET expires_on = current_date + 7").execute(&s.p.app.pool).await.unwrap();
    assert_eq!((look().await, look().await), (1, 1));
    sqlx::query("UPDATE bookings.pack SET expires_on = current_date + 8").execute(&s.p.app.pool).await.unwrap();
    assert_eq!(look().await, 2, "another last day is another thing to say");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_account_that_only_looks_alike_is_not_used(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let ada = staff(&s.p, "Rosa").await;
    // The number and the name instead of the codes: nobody can write that any more, and what was published before counts for nothing.
    let old = json!({ "name": "Ten", "account": "4100", "tax": "Services", "products": [s.ten] });
    let r = ada.send("POST", "/v1/content", Some(json!({ "kind": "account_map", "values": old }))).await;
    assert_eq!((r.status.as_u16(), r.body["detail"].as_str()), (422, Some("Choose an account.")), "{}", r.body);
    s.town.sql(&format!(
        "WITH i AS (INSERT INTO catalog.item (id, kind) VALUES (gen_random_uuid(), 'account_map') RETURNING id)
         INSERT INTO catalog.version (id, item_id, number, title, body, origin, written_by, published_by) SELECT gen_random_uuid(), id, 1, 'Ten', '{old}', 'import', '{{}}', '{{}}' FROM i"
    )).await.unwrap();
    let r = s.p.post("/v1/desk/sales", s.cart(json!([line(s.ten, 20_000)]), cash(20_000))).await;
    let says = r.body["detail"].as_str().unwrap();
    assert!(r.status == 409 && says.contains("Choose an account"), "{} {}", r.status, r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_release_before_still_takes_and_gives_back(pool: PgPool) {
    let s = Shop::open(pool).await;
    s.covers().await;
    let pack = s.sold().await["lines"][0]["pack_id"].clone();
    let class = s.town.add(&at(3, "18:00"), json!({})).await;
    assert_eq!(s.book(&class, s.p.ada).await.status, 201);
    // What that program writes: the number and the booking, and no line.
    let old = async |used: i32, holds: bool| {
        let mut tx = s.p.app.pool.begin().await.unwrap();
        sqlx::query("UPDATE bookings.pack SET used = used + $1").bind(used).execute(&mut *tx).await.unwrap();
        sqlx::query("UPDATE bookings.booking SET pack_used = $1 WHERE pack_id IS NOT NULL").bind(holds).execute(&mut *tx).await.unwrap();
        tx.commit().await
    };
    old(-1, false).await.unwrap();
    s.adds_up().await;
    old(1, true).await.unwrap();
    s.adds_up().await;
    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM bookings.pack_line ORDER BY number").fetch_all(&s.p.app.pool).await.unwrap();
    assert_eq!(kinds, ["bought", "taken", "given_back", "taken"]);
    assert_eq!(s.pack(&pack).await["pack"]["used"], 1);
    assert!(old(1, true).await.is_err(), "a number without a booking behind it is refused");
}
