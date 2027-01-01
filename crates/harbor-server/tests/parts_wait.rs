//! A file changes a membership that Harbor charges, and who pays for it. Nothing of that is written before a person says yes to it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::month;
use chrono::{Days, Months, NaiveDate};
use common::{actor, app, charged_elsewhere, folder};
use harbor::app::App;
use harbor::imports::run_folder;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

/// Ada is a member, and Ben, a member himself, pays a part of hers.
#[derive(Clone, Copy)]
struct Sent<'a> {
    /// Club, price and currency of Ada's membership.
    ada: (&'a str, &'a str, &'a str),
    /// The rows of who pays for it, without their number and membership.
    part: &'a str,
    /// More people on it, and freezes, as the files have them.
    people: &'a str,
    freezes: &'a str,
}

const BEFORE: Sent<'static> = Sent { ada: ("CA", "129.00", "USD"), part: "ben,amount,50.00,USD,,", people: "", freezes: "" };

async fn sent(app: &App, s: Sent<'_>) -> Uuid {
    let first = month().0;
    let (joined, billed) = (first - Months::new(5), first - Days::new(1));
    let row = |id: &str, club: &str, payer: &str, price: &str, currency: &str| format!("{id},L1,{club},{payer},active,{joined},{billed},{price},{currency}\n");
    let files = folder(&[
        ("clubs", "id,name,time_zone,currency,country\nCA,Tidewater a,America/New_York,USD,US\nCB,Tidewater b,America/New_York,EUR,US\n"),
        ("people", "id,first_name,last_name,birth_date\nada,Ada,Moss,1980-02-03\nben,Ben,Reed,1980-02-03\ncleo,Cleo,Hart,1980-02-03\n"),
        ("plans", "id,name,billing_cadence\nL1,One Club,monthly\n"),
        (
            "memberships",
            &format!(
                "id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n{}{}",
                row("M1", s.ada.0, "ada", s.ada.1, s.ada.2),
                row("M2", "CA", "ben", "129.00", "USD")
            ),
        ),
        ("membership_payers", &format!("id,membership_id,person_id,pays,amount,currency,percent,ends_on\nS1,M1,{}\nS2,M1,ada,rest,,,,\n", s.part)),
        ("membership_people", &format!("id,membership_id,person_id\nP1,M1,ada\nP2,M2,ben\n{}", s.people)),
        ("freezes", &format!("id,membership_id,starts_on,ends_on,reason\n{}", s.freezes)),
    ]);
    let done = run_folder(app, &files, "files", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    done.id
}

/// What Harbor keeps of Ada's membership: its price, who pays which part in which currency, who is on it and when it is frozen.
async fn kept(pool: &PgPool) -> serde_json::Value {
    let sql = "SELECT jsonb_build_object(
                 'price', (SELECT jsonb_agg(amount_minor || ' ' || currency ORDER BY id) FROM memberships.membership_price_line WHERE membership_id = m.id),
                 'parts', (SELECT jsonb_agg(concat_ws(' ', h.first_name, 'amount', s.amount_minor, a.currency, 'ppm', s.share_ppm, 'to', s.ends_on) ORDER BY s.id)
                   FROM billing.split s JOIN billing.account a ON a.id = s.account_id JOIN people.person h ON h.id = a.person_id WHERE s.membership_id = m.id),
                 'people', (SELECT jsonb_agg(h.first_name ORDER BY h.first_name) FROM memberships.membership_person o JOIN people.person h ON h.id = o.person_id WHERE o.membership_id = m.id),
                 'freezes', (SELECT jsonb_agg(f.starts_on || ' ' || f.ends_on ORDER BY f.starts_on) FROM memberships.membership_freeze f WHERE f.membership_id = m.id))
               FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id WHERE r.file = 'memberships' AND r.source_key = 'M1'";
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Loads the first files, which Harbor then charges by, and the next ones. Nobody says yes.
async fn nothing_changes(pool: PgPool, next: Sent<'_>) {
    nothing_changes_from(pool, BEFORE, next).await;
}

async fn nothing_changes_from(pool: PgPool, before: Sent<'_>, next: Sent<'_>) {
    let app = app(pool.clone());
    sent(&app, before).await;
    // A club that came with a file is charged by the other system until somebody says otherwise.
    charged_elsewhere(&pool, false).await;
    assert!(harbor_charges(&pool).await);
    let stood = kept(&pool).await;
    assert_eq!((&stood["parts"], &stood["price"]), (&json!(["Ben amount 5000 USD ppm to"]), &json!(["12900 USD"])), "{stood}");
    let other_price = sent(&app, Sent { ada: ("CA", "149.00", "USD"), ..before }).await;
    assert_eq!((kept(&pool).await, waits(&pool, other_price).await), (stood.clone(), true), "a price alone waits");

    let batch = sent(&app, next).await;
    assert_eq!(kept(&pool).await, stood, "nobody said yes");
    assert!(waits(&pool, batch).await, "the import says that it waits");
}

/// Whether Harbor charges everybody at every club.
async fn harbor_charges(pool: &PgPool) -> bool {
    sqlx::query_scalar("SELECT bool_and(platform.billed_by_harbor(c.id, p.id)) FROM platform.club c, people.person p").fetch_one(pool).await.unwrap()
}

async fn waits(pool: &PgPool, batch: Uuid) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.import_problem WHERE batch_id = $1 AND severity = 'refused')")
        .bind(batch)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Before the switch a club answers no question about any of it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn all_of_it_is_followed_while_the_other_system_charges(pool: PgPool) {
    let app = app(pool.clone());
    sent(&app, BEFORE).await;
    charged_elsewhere(&pool, true).await;
    assert!(!harbor_charges(&pool).await);
    let (day, later, end) = (month().1 + Months::new(1), month().1 + Months::new(3), month().1 + Months::new(2));
    let freeze = |id: &str, day: NaiveDate, days| format!("{id},M1,{day},{},Travel\n", day + Days::new(days));
    let (long, short, second) = (freeze("F1", day, 20), freeze("F1", day, 5), freeze("F2", later, 20));
    let (both, until) = (short.clone() + &second, format!("cleo,amount,50.00,USD,,{end}"));
    let stands = |price: &str, part: &str, people: &[&str], freezes: &[(NaiveDate, u64)]| {
        let freezes = (!freezes.is_empty()).then(|| freezes.iter().map(|(from, days)| format!("{from} {}", *from + Days::new(*days))).collect::<Vec<_>>());
        json!({ "price": [price], "parts": [part], "people": people, "freezes": freezes })
    };
    let ada = ("CA", "139.00", "USD");
    let (one, two) = (["Ada"].as_slice(), ["Ada", "Cleo"].as_slice());
    let ends = format!("Cleo amount 5000 USD ppm to {end}");
    for (next, now) in [
        (Sent { part: "ben,amount,40.00,USD,,", ..BEFORE }, stands("12900 USD", "Ben amount 4000 USD ppm to", one, &[])),
        (Sent { ada, part: "ben,percent,,,25,", ..BEFORE }, stands("13900 USD", "Ben amount USD ppm 250000 to", one, &[])),
        (Sent { ada, part: "cleo,amount,50.00,USD,,", ..BEFORE }, stands("13900 USD", "Cleo amount 5000 USD ppm to", one, &[])),
        (Sent { ada, part: &until, freezes: &long, ..BEFORE }, stands("13900 USD", &ends, one, &[(day, 20)])),
        (Sent { ada, part: &until, freezes: &short, ..BEFORE }, stands("13900 USD", &ends, one, &[(day, 5)])),
        (Sent { ada, part: &until, freezes: &both, ..BEFORE }, stands("13900 USD", &ends, one, &[(day, 5), (later, 20)])),
        (Sent { ada, part: &until, freezes: &second, ..BEFORE }, stands("13900 USD", &ends, one, &[(later, 20)])),
        (Sent { ada, part: &until, freezes: &second, people: "P3,M1,cleo\n" }, stands("13900 USD", &ends, two, &[(later, 20)])),
        (
            Sent { ada: ("CB", "119.00", "EUR"), part: "ben,amount,40.00,EUR,,", freezes: &second, people: "P3,M1,cleo\n" },
            stands("11900 EUR", "Ben amount 4000 EUR ppm to", two, &[(later, 20)]),
        ),
    ] {
        let batch = sent(&app, next).await;
        assert_eq!((kept(&pool).await, waits(&pool, batch).await), (now, false));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_in_a_new_currency_waits_with_its_membership(pool: PgPool) {
    nothing_changes(pool, Sent { ada: ("CB", "119.00", "EUR"), part: "ben,amount,40.00,EUR,,", ..BEFORE }).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_amount_waits_with_its_membership(pool: PgPool) {
    nothing_changes(pool, Sent { ada: ("CA", "139.00", "USD"), part: "ben,amount,40.00,USD,,", ..BEFORE }).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_amount_alone_waits_too(pool: PgPool) {
    nothing_changes(pool, Sent { part: "ben,amount,40.00,USD,,", ..BEFORE }).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_percentage_waits_with_its_membership(pool: PgPool) {
    nothing_changes(pool, Sent { ada: ("CA", "139.00", "USD"), part: "ben,percent,,,25,", ..BEFORE }).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_payer_of_the_part_waits_with_the_membership(pool: PgPool) {
    nothing_changes(pool, Sent { ada: ("CA", "139.00", "USD"), part: "cleo,amount,50.00,USD,,", ..BEFORE }).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_end_of_a_part_waits_with_the_membership(pool: PgPool) {
    let end: NaiveDate = month().1 + Months::new(2);
    nothing_changes(pool, Sent { ada: ("CA", "139.00", "USD"), part: &format!("ben,amount,50.00,USD,,{end}"), ..BEFORE }).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_person_waits_with_the_membership(pool: PgPool) {
    nothing_changes(pool, Sent { ada: ("CA", "139.00", "USD"), people: "P3,M1,cleo\n", ..BEFORE }).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_waits_with_the_membership(pool: PgPool) {
    let day = month().1 + Months::new(1);
    nothing_changes(pool, Sent { ada: ("CA", "139.00", "USD"), freezes: &format!("F1,M1,{day},{},Travel\n", day + Days::new(20)), ..BEFORE }).await;
}

/// Harbor charges for the days it loses, so this is asked about by itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_that_gets_shorter_waits(pool: PgPool) {
    let day = month().1 + Months::new(1);
    let freeze = |days| format!("F1,M1,{day},{},Travel\n", day + Days::new(days));
    nothing_changes_from(pool, Sent { freezes: &freeze(20), ..BEFORE }, Sent { freezes: &freeze(5), ..BEFORE }).await;
}

/// The same where a complete export no longer has it, and still has another one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_that_is_gone_waits(pool: PgPool) {
    let (day, later) = (month().1 + Months::new(1), month().1 + Months::new(3));
    let freeze = |id: &str, day: NaiveDate| format!("{id},M1,{day},{},Travel\n", day + Days::new(20));
    let both = freeze("F1", day) + &freeze("F2", later);
    nothing_changes_from(pool, Sent { freezes: &both, ..BEFORE }, Sent { freezes: &freeze("F2", later), ..BEFORE }).await;
}
