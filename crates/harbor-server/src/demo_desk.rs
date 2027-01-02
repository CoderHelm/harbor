//! Tidewater's front desk: entries, stock, papers, messages and machines, all invented.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::access::Club;
use crate::app::App;
use crate::billing::ledger::{Post, post};
use crate::documents::{Question, fill, print_of, values};
use crate::messages::facts::{Happened, gather};
use crate::messages::prepare;
use crate::pdf::{self, Paper};

fn staff() -> Value {
    json!({ "kind": "staff", "id": Uuid::nil(), "name": "Marta Quill" })
}

/// Name, category, barcode, price, tax rate, on hand, low at, counted.
type Item = (&'static str, &'static str, &'static str, i64, i32, i32, Option<i32>, bool);

const ITEMS: &[Item] = &[
    ("Water, half litre", "Drinks", "0850001000016", 250, 0, 96, Some(24), true),
    ("Electrolyte drink", "Drinks", "0850001000023", 395, 888, 41, Some(12), true),
    ("Coffee", "Drinks", "", 350, 888, 0, None, false),
    ("Protein bar", "Snacks", "0850001000047", 375, 888, 58, Some(20), true),
    ("Banana", "Snacks", "", 100, 0, 0, None, false),
    ("Swim goggles", "Gear", "0850001000061", 2400, 888, 9, Some(6), true),
    ("Swim cap", "Gear", "0850001000078", 1200, 888, 22, Some(8), true),
    ("Squash balls, two", "Gear", "0850001000085", 900, 888, 4, Some(6), true),
    ("Combination lock", "Gear", "0850001000092", 1450, 888, 13, Some(5), true),
    ("Towel to rent", "Services", "0850001000108", 300, 0, 0, None, false),
    ("Racket restring", "Services", "", 3200, 0, 0, None, false),
    ("Tidewater hoodie", "Clothing", "0850001000122", 5800, 0, 17, Some(6), true),
    ("Tidewater cap", "Clothing", "0850001000139", 2600, 0, 0, Some(6), true),
];

const WAIVER: &str = "Swimming, climbing and court games can hurt you, even when everyone is careful. We ask everyone under 18 to have a grown-up agree to this before they take part.\n\n\
# What you agree to\n\nI, {{signer}}, may sign for {{full_name}}, born {{birth_date}}. I know that sport has risks, such as falls, collisions and water, and I agree that {{first_name}} takes part at {{club}}.\n\n\
# What we do\n\n- A lifeguard is at the pool whenever it is open.\n- Coaches are checked and trained in first aid.\n- We call you at once if {{first_name}} is hurt, on the number you gave us.\n\n\
# What we ask of you\n\n- Tell us about anything a coach should know.\n- Children under 12 come with a grown-up, except in a coached group.\n\n\
# If something goes wrong\n\nIf {{first_name}} needs a doctor and we cannot reach you, you agree that we call one. This paper does not take away any right the law gives you.";
const HOUSE: &str = "Welcome to {{club}}. These few rules keep it pleasant for everybody.\n\n- Bring your card or your code. We ask who you are when you have neither.\n- Wash before you swim, and wipe down what you used.\n- Lockers are for the day.\n- Guests come with a member, and check in at the desk.\n\nSigned on {{today}}.";
const ENDED: &str = "Dear {{full_name}},\n\nThis confirms that your {{plan}} membership of {{club}} ends on {{ends_on}}. You can come until then as always.\n\nYour balance today is {{balance}}. Nothing more is charged after the last day.\n\nThank you for your time with us.\n\nTidewater";

pub async fn front_desk(app: &App) -> anyhow::Result<()> {
    let db = &app.pool;
    let done: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM access.point)").fetch_one(db).await?;
    if done {
        return Ok(());
    }
    let clubs: Vec<Club> = sqlx::query_as("SELECT id, name, time_zone, currency::text AS currency FROM platform.club ORDER BY id").fetch_all(db).await?;
    let desks = places(db, &clubs).await?;
    stock(db, &clubs).await?;
    let waiver = papers(db).await?;
    if let Some(club) = clubs.first() {
        sign(app, club, waiver).await?;
        todos(db, club).await?;
    }
    let now = Utc::now();
    for (club, desk) in clubs.iter().zip(&desks) {
        let mut tx = db.begin().await?;
        entries(&mut tx, club.id, *desk, None, now).await?;
        just_now(&mut tx, club.id, *desk, now).await?;
        tx.commit().await?;
        guests(db, club).await?;
        sales(db, club, *desk).await?;
    }
    sending(db).await?;
    Ok(())
}

/// Goes on with the invented day until this moment. A copy of the demo is made hours before somebody opens it, and without
/// this nobody would have come in since.
pub async fn up_to_now(db: &PgPool, now: DateTime<Utc>) -> crate::error::Result<()> {
    let mut tx = db.begin().await?;
    let last: Vec<(Uuid, Uuid, DateTime<Utc>)> =
        sqlx::query_as("SELECT c.id, e.point_id, e.happened_at FROM platform.club c CROSS JOIN LATERAL (SELECT point_id, happened_at FROM access.entry WHERE club_id = c.id AND point_id IS NOT NULL ORDER BY happened_at DESC LIMIT 1) e ORDER BY c.id")
            .fetch_all(&mut *tx)
            .await?;
    for (club, desk, at) in last {
        entries(&mut tx, club, desk, Some(at), now).await?;
        just_now(&mut tx, club, desk, now).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// One club asks about overdue bills at the door from the first day.
pub async fn asks_about_bills(db: &PgPool) -> anyhow::Result<()> {
    sqlx::query("UPDATE billing.club_settings SET grace_days = 0 WHERE club_id IN (SELECT id FROM platform.club WHERE name = 'Tidewater Foundry')")
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO access.club_rule (club_id, owes_limit_minor) SELECT id, 0 FROM platform.club WHERE name = 'Tidewater Foundry' ON CONFLICT DO NOTHING",
    )
    .execute(db)
    .await?;
    Ok(())
}

async fn places(db: &PgPool, clubs: &[Club]) -> anyhow::Result<Vec<Uuid>> {
    let mut desks = Vec::new();
    for (n, club) in clubs.iter().enumerate() {
        let (desk, door) = (Uuid::now_v7(), Uuid::now_v7());
        for (id, name, kind) in [(desk, "Front desk", "desk"), (door, "Pool door", "door")] {
            sqlx::query("INSERT INTO access.point (id, club_id, name, kind) VALUES ($1, $2, $3, $4)")
                .bind(id)
                .bind(club.id)
                .bind(name)
                .bind(kind)
                .execute(db)
                .await?;
        }
        sqlx::query("INSERT INTO desk.club_pay_method (club_id, method) SELECT $1, unnest(ARRAY['cash', 'on_account', 'credit', 'check'])")
            .bind(club.id)
            .execute(db)
            .await?;
        // One of each: connected, quiet since last night, waiting to be paired, and lost.
        let working = json!([{ "name": "Scanner on /dev/ttyACM0", "kind": "scanner", "working": true, "detail": null }, { "name": "Pool door", "kind": "door", "working": n != 1, "detail": if n == 1 { json!("It did not answer.") } else { Value::Null } }]);
        let machines = [
            (desk, "Desk computer", "desk", Some(0), json!([{ "name": "Keyboard scanner", "kind": "scanner", "working": true, "detail": null }]), None),
            (door, "Pool door controller", "door", Some(if n == 2 { 14 * 60 } else { 1 }), working, None),
            (desk, "Lobby tablet", "desk", if n == 0 { None } else { Some(3) }, json!([]), None),
            (desk, "Old desk laptop", "desk", Some(60 * 24 * 40), json!([]), Some("Stolen from the car park")),
        ];
        for (point, name, kind, minutes, devices, off) in machines {
            sqlx::query(
                "INSERT INTO access.machine (id, club_id, point_id, name, kind, paired_at, last_seen_at, key_hash, program_version, platform, devices, switched_off_at, switched_off_why)
                 VALUES ($1, $2, $3, $4, $5, CASE WHEN $6::int IS NOT NULL THEN now() - interval '200 days' END, now() - make_interval(mins => $6), $7, CASE WHEN $6 IS NOT NULL THEN '0.1.0' END,
                   CASE WHEN $6 IS NOT NULL THEN 'linux x86_64' END, $8, CASE WHEN $9::text IS NOT NULL THEN now() - interval '40 days' END, $9)",
            )
            .bind(Uuid::now_v7())
            .bind(club.id)
            .bind(point)
            .bind(name)
            .bind(kind)
            .bind(minutes)
            .bind(minutes.filter(|_| off.is_none()).map(|_| crate::auth::hash(&crate::auth::secret())))
            .bind(devices)
            .bind(off)
            .execute(db)
            .await?;
        }
        desks.push(desk);
    }
    sqlx::query(
        "INSERT INTO access.plan_access (id, plan_id, every_club) SELECT gen_random_uuid(), id, true FROM catalog.plan WHERE name IN ('All Clubs', 'Annual')",
    )
    .execute(db)
    .await?;
    sqlx::query("INSERT INTO access.plan_access (id, plan_id, days, opens, closes) SELECT gen_random_uuid(), id, '{1,2,3,4,5}', 600, 960 FROM catalog.plan WHERE name = 'Off Peak'").execute(db).await?;
    Ok(desks)
}

async fn stock(db: &PgPool, clubs: &[Club]) -> anyhow::Result<()> {
    let actor = staff();
    for (name, category, barcode, price, tax, on_hand, low, counted) in ITEMS {
        let item = Uuid::now_v7();
        sqlx::query("INSERT INTO desk.item (id, name, category, counted) VALUES ($1, $2, $3, $4)")
            .bind(item)
            .bind(name)
            .bind(category)
            .bind(counted)
            .execute(db)
            .await?;
        if !barcode.is_empty() {
            sqlx::query("INSERT INTO desk.item_barcode (barcode, item_id) VALUES ($1, $2)").bind(barcode).bind(item).execute(db).await?;
        }
        for (n, club) in clubs.iter().enumerate() {
            sqlx::query("INSERT INTO desk.item_club (item_id, club_id, price_minor, currency, tax_rate, low_at) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(item)
                .bind(club.id)
                .bind(price)
                .bind(&club.currency)
                .bind(tax)
                .bind(low)
                .execute(db)
                .await?;
            // Members pay a little less for what they take after a swim.
            if *category == "Drinks" {
                sqlx::query("INSERT INTO desk.item_rate (item_id, club_id, price_minor) VALUES ($1, $2, $3)")
                    .bind(item)
                    .bind(club.id)
                    .bind(price - 50)
                    .execute(db)
                    .await?;
            }
            if !counted {
                continue;
            }
            let first = on_hand + 30 + n as i32 * 3;
            for (kind, quantity, why, days) in [
                ("delivery", first, None, 24),
                ("write_off", -2, Some("Damaged in the delivery"), 23),
                ("adjustment", on_hand - first + 2, Some("Given to the swim meet"), 6),
            ] {
                sqlx::query("INSERT INTO desk.stock_movement (id, item_id, club_id, kind, quantity, reason, actor, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, now() - make_interval(days => $8))")
                    .bind(Uuid::now_v7())
                    .bind(item)
                    .bind(club.id)
                    .bind(kind)
                    .bind(quantity)
                    .bind(why)
                    .bind(&actor)
                    .bind(days)
                    .execute(db)
                    .await?;
            }
        }
    }
    Ok(())
}

/// Makes the templates and what they are asked for, and gives back the waiver's version.
async fn papers(db: &PgPool) -> anyhow::Result<Uuid> {
    let ask = |key: &str, label: &str, kind: &str, choices: &[&str], needed, health| Question {
        key: key.into(),
        label: label.into(),
        kind: kind.into(),
        choices: choices.iter().map(|c| c.to_string()).collect(),
        needed,
        health,
    };
    let questions = vec![
        ask("swims", "How well do they swim?", "choice", &["Not yet", "One length", "Several lengths"], true, false),
        ask("photos", "May we take photos at events?", "yes_no", &[], true, false),
        ask("health", "Is there anything about their health a coach should know?", "text", &[], false, true),
    ];
    let mut made = Vec::new();
    for (name, kind, title, body, questions) in [
        ("Waiver for juniors", "waiver", "Waiver for juniors", WAIVER, questions),
        ("House rules", "form", "House rules", HOUSE, vec![]),
        ("Membership has ended", "letter", "Your membership has ended", ENDED, vec![]),
    ] {
        let (id, version) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO documents.template (id, name, kind) VALUES ($1, $2, $3)").bind(id).bind(name).bind(kind).execute(db).await?;
        sqlx::query("INSERT INTO documents.template_version (id, template_id, number, title, body, questions, published_at, published_by) VALUES ($1, $2, 1, $3, $4, $5, now() - interval '300 days', $6)")
            .bind(version)
            .bind(id)
            .bind(title)
            .bind(body)
            .bind(sqlx::types::Json(questions))
            .bind(staff())
            .execute(db)
            .await?;
        made.push((id, version));
    }
    sqlx::query("INSERT INTO documents.requirement (id, template_id, age_to, renew_months, stops_entry) VALUES ($1, $2, 17, 12, true)")
        .bind(Uuid::now_v7())
        .bind(made[0].0)
        .execute(db)
        .await?;
    sqlx::query("INSERT INTO documents.letter_rule (id, event_type, template_id) VALUES ($1, 'membership.state_changed:ended', $2)")
        .bind(Uuid::now_v7())
        .bind(made[2].0)
        .execute(db)
        .await?;
    Ok(made[0].1)
}

fn signed(title: &str, club: &str, body: &str, print: &str, name: &str, at: DateTime<Utc>) -> anyhow::Result<Vec<u8>> {
    Ok(pdf::write(&Paper {
        title,
        club,
        body,
        answers: vec![("How well do they swim?".into(), "Several lengths".into())],
        signing: vec![
            ("Signed by".into(), name.into()),
            ("When".into(), at.format("%Y-%m-%d %H:%M UTC").to_string()),
            ("How".into(), "With a link that Harbor sent by email".into()),
        ],
        signature: Some((name, None)),
        made_at: at,
        foot: &format!("Text fingerprint {print}"),
        large: pdf::Large::default(),
    })?)
}

/// The file of an invented paper, as it was first written.
pub async fn paper(db: &mut PgConnection, id: Uuid) -> anyhow::Result<Option<Vec<u8>>> {
    let row: Option<(String, String, String, String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT d.title, coalesce(c.name, ''), d.body, d.text_sha256, d.signed_name, d.created_at FROM documents.document d LEFT JOIN platform.club c ON c.id = d.club_id
         WHERE d.id = $1 AND d.kind = 'waiver' AND d.sign_link_id IS NULL",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    row.map(|(title, club, body, print, name, at)| signed(&title, &club, &body, &print, &name, at)).transpose()
}

/// Parents signed for most of the children. A few did not yet.
async fn sign(app: &App, home: &Club, version: Uuid) -> anyhow::Result<()> {
    let db = &app.pool;
    let clubs: Vec<Club> = sqlx::query_as("SELECT id, name, time_zone, currency::text AS currency FROM platform.club").fetch_all(db).await?;
    let (title, body): (String, String) =
        sqlx::query_as("SELECT title, body FROM documents.template_version WHERE id = $1").bind(version).fetch_one(db).await?;
    let children: Vec<(Uuid, Uuid, Uuid, String, Vec<Uuid>)> = sqlx::query_as(
        "SELECT DISTINCT ON (p.id) p.id, g.id, coalesce(p.home_club_id, $1), g.first_name || ' ' || g.last_name,
           ARRAY(SELECT m.club_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
             WHERE mp.person_id = p.id AND m.state = 'active' AND people.is_adult(g))
         FROM people.person p JOIN people.relationship r ON r.to_person_id = p.id AND 'sign_for' = ANY(r.rights)
         JOIN people.person g ON g.id = r.from_person_id WHERE p.birth_date > platform.today(coalesce(p.home_club_id, $1)) - interval '18 years' ORDER BY p.id, g.id",
    )
    .bind(home.id)
    .fetch_all(db)
    .await?;
    let mut conn = db.acquire().await?;
    // Whoever shows the demo can have a parent sign for a child at each club. Two, as one of them may also owe something.
    let at = |club: Uuid| children.iter().enumerate().filter(move |(_, c)| c.4.contains(&club)).map(|(n, _)| n).take(2);
    let to_show: Vec<usize> = clubs.iter().flat_map(|c| at(c.id)).collect();
    for (n, (child, parent, club, name, _)) in children.into_iter().enumerate().filter(|(n, _)| n % 9 != 4 && !to_show.contains(n)) {
        let club = clubs.iter().find(|c| c.id == club);
        // One in thirty was signed so long ago that it has run out.
        let at = Utc::now() - Duration::days(if n % 30 == 7 { 380 } else { 5 + (n as i64 * 37) % 320 }) - Duration::minutes(n as i64 * 13 % 600);
        let filled = fill(&body, &values(&mut conn, child, Some(parent), None, club).await?);
        let print = print_of(&title, &filled, &[])?;
        let id = Uuid::now_v7();
        let bytes = signed(&title, club.map_or("", |c| &c.name), &filled, &print, &name, at)?;
        let key = format!("documents/signed/{id}.pdf");
        app.files.keep(&key, bytes.clone(), at + Duration::days(7 * 365)).await?;
        sqlx::query(
            "INSERT INTO documents.document (id, person_id, club_id, template_version_id, kind, title, body, text_sha256, object_key, file_sha256, size_bytes, signer_person_id, signed_name, signed_as, signed_through, good_until, created_at, electronic_at, electronic, template_id)
             SELECT $1, $2, $3, $4, 'waiver', $5, $6, $7, $8, $9, $10, $11, $12, 'guardian', 'email', ($13::timestamptz + interval '12 months')::date, $13, $13, 'Agreed to sign on a screen.', template_id FROM documents.template_version WHERE id = $4",
        )
        .bind(id)
        .bind(child)
        .bind(club.map(|c| c.id))
        .bind(version)
        .bind(&title)
        .bind(&filled)
        .bind(&print)
        .bind(&key)
        .bind(hex::encode(Sha256::digest(&bytes)))
        .bind(bytes.len() as i64)
        .bind(parent)
        .bind(&name)
        .bind(at)
        .execute(&mut *conn)
        .await?;
        sqlx::query("INSERT INTO documents.answer (document_id, question, label, type, value, health) VALUES ($1, 'swims', 'How well do they swim?', 'choice', '\"Several lengths\"', false)").bind(id).execute(&mut *conn).await?;
    }
    Ok(())
}

/// A few things that come up when somebody walks in.
async fn todos(db: &PgPool, club: &Club) -> anyhow::Result<()> {
    for (n, note) in [
        "Left a blue jacket here on Sunday. It is behind the desk.",
        "Asked to speak to Marta about swim lessons.",
        "Wants to move to the Family plan. Ask before they leave.",
    ]
    .iter()
    .enumerate()
    {
        sqlx::query(
            "INSERT INTO people.person_note (id, person_id, body, author, club_id, at_desk, written_at)
             SELECT $1, mp.person_id, $2, 'Marta Quill', $3, true, now() - make_interval(hours => $4) FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
             WHERE m.club_id = $3 AND m.state = 'active' ORDER BY mp.id OFFSET $5 LIMIT 1",
        )
        .bind(Uuid::now_v7())
        .bind(note)
        .bind(club.id)
        .bind(5 + n as i32 * 20)
        .bind(n as i64 * 11 + 3)
        .execute(db)
        .await?;
    }
    // Somebody has a birthday today, whenever this is loaded.
    sqlx::query(
        "UPDATE people.person SET birth_date = make_date(extract(year FROM birth_date)::int, extract(month FROM platform.today($1))::int, least(extract(day FROM platform.today($1))::int, 28))
         WHERE id IN (SELECT mp.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id WHERE m.club_id = $1 AND m.state = 'active' ORDER BY mp.id OFFSET 20 LIMIT 2)",
    )
    .bind(club.id)
    .execute(db)
    .await?;
    Ok(())
}

/// A month of people coming in, busiest before and after work, and today up to now. With `after`, only who came since then.
async fn entries(db: &mut PgConnection, club: Uuid, desk: Uuid, after: Option<DateTime<Utc>>, now: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query(
        "WITH member AS (SELECT mp.person_id, row_number() OVER (ORDER BY mp.id) AS n, count(*) OVER () AS many FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
             WHERE m.club_id = $1 AND m.state IN ('active', 'frozen')),
           visit AS (SELECT d, k, (ARRAY[6, 7, 7, 8, 9, 10, 12, 12, 15, 16, 17, 17, 18, 18, 19, 20])[1 + (k * 7 + d * 3) % 16] AS hour, (k * 37 + d * 11) % 60 AS minute, (k * 131 + d * 977) AS pick
             FROM generate_series(0, 30) d, generate_series(1, 38) k WHERE k <= 24 + (d * 5) % 14),
           came AS (SELECT v.*, m.person_id, platform.moment(platform.local($5, c.zone_moments, c.zone_offsets)::date - d + make_time(hour, minute, (k * 13) % 60), c.zone_moments, c.zone_offsets) AS at FROM visit v JOIN member m ON m.n = 1 + v.pick % m.many JOIN platform.club c ON c.id = $1)
         INSERT INTO access.entry (id, club_id, point_id, person_id, let_in, how, reason, words, overruled, note, actor, happened_at, recorded_at)
         SELECT gen_random_uuid(), $1, $2, person_id, k % 13 <> 0, CASE k % 5 WHEN 0 THEN 'card' WHEN 3 THEN 'no_card' ELSE 'code' END, CASE WHEN k % 13 = 0 THEN 'frozen' WHEN k % 29 = 0 THEN 'unsigned' ELSE 'ok' END,
           CASE WHEN k % 13 = 0 THEN 'The plan is frozen.' WHEN k % 29 = 0 THEN 'To sign first: Waiver for juniors.' ELSE 'Come in' END, k % 29 = 0, CASE WHEN k % 29 = 0 THEN 'A parent is on the way to sign' END, $3, at, at
         FROM came WHERE at < $5 AND ($4::timestamptz IS NULL OR at > $4)",
    )
    .bind(club)
    .bind(desk)
    .bind(staff())
    .bind(after)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Five who came in within the last half hour, and one whose plan is frozen and who still stands at the desk, whatever the
/// hour is. Whoever the invented day already brought in that time counts, but one who was refused only if their plan is
/// frozen: the desk asks that again and would find nothing in the way.
async fn just_now(db: &mut PgConnection, club: Uuid, desk: Uuid, now: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query(
        "WITH plans AS (SELECT mp.person_id, bool_or(m.club_id = $1) AS here, bool_and(m.state = 'frozen') AS frozen, bool_or(m.state = 'frozen') AS partly
             FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id WHERE mp.ends_on IS NULL AND m.state IN ('active', 'frozen') GROUP BY mp.person_id),
           who AS (SELECT person_id, frozen, row_number() OVER (PARTITION BY frozen ORDER BY seen.at > $4 - interval '4 hours', md5(person_id::text || $4::timestamptz::date::text)) AS n
             FROM plans JOIN people.person p ON p.id = person_id CROSS JOIN LATERAL (SELECT coalesce(max(happened_at), '-infinity') AS at FROM access.entry WHERE person_id = p.id) seen
             WHERE here AND frozen = partly AND (frozen OR p.birth_date < $4::date - interval '18 years') AND seen.at < $4 - interval '30 minutes'),
           at AS (SELECT * FROM (VALUES (false, 1, 27), (false, 2, 19), (false, 3, 12), (false, 4, 6), (false, 5, 2), (true, 1, 4)) v(frozen, n, ago)
             WHERE n > (SELECT count(*) FROM access.entry e WHERE e.club_id = $1 AND e.let_in <> v.frozen AND e.happened_at > $4 - interval '30 minutes'
               AND (e.let_in OR e.person_id IN (SELECT person_id FROM plans WHERE frozen))))
         INSERT INTO access.entry (id, club_id, point_id, person_id, let_in, how, reason, words, actor, happened_at, recorded_at)
         SELECT gen_random_uuid(), $1, $2, person_id, NOT frozen, CASE WHEN n = 2 THEN 'card' ELSE 'code' END, CASE WHEN frozen THEN 'frozen' ELSE 'ok' END,
           CASE WHEN frozen THEN 'The plan is frozen.' ELSE 'Come in' END, $3, $4 - make_interval(mins => ago), $4 - make_interval(mins => ago)
         FROM who JOIN at USING (frozen, n)",
    )
    .bind(club)
    .bind(desk)
    .bind(staff())
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Two who come as the guests of members today.
async fn guests(db: &PgPool, club: &Club) -> anyhow::Result<()> {
    for (n, name) in ["Priya Seaborne", "Tom Ashdown"].iter().enumerate() {
        sqlx::query(
            "INSERT INTO access.guest_pass (id, club_id, host_person_id, name, valid_on, made_by) SELECT $1, $2, person_id, $3, platform.today($2), $4 FROM access.entry WHERE club_id = $2 AND let_in ORDER BY happened_at DESC OFFSET $5 LIMIT 1",
        )
        .bind(Uuid::now_v7())
        .bind(club.id)
        .bind(name)
        .bind(staff())
        .bind(n as i64 * 3)
        .execute(db)
        .await?;
    }
    Ok(())
}

async fn sales(db: &PgPool, club: &Club, desk: Uuid) -> anyhow::Result<()> {
    let drawer = Uuid::now_v7();
    // Whoever works at this desk opened it, so they can count it as well.
    let opener: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('kind', 'staff', 'id', u.id, 'name', u.name) FROM platform.staff_role h JOIN platform.role r ON r.id = h.role_id
         JOIN platform.staff_user u ON u.id = h.staff_user_id WHERE r.name = 'Front desk' AND $1 = ANY(h.clubs) ORDER BY u.name LIMIT 1",
    )
    .bind(club.id)
    .fetch_optional(db)
    .await?;
    sqlx::query("INSERT INTO desk.drawer (id, club_id, point_id, currency, float_minor, opened_by, opened_at) VALUES ($1, $2, $3, $4, 15000, $5, now() - interval '3 hours')")
        .bind(drawer)
        .bind(club.id)
        .bind(desk)
        .bind(&club.currency)
        .bind(opener.unwrap_or_else(staff))
        .execute(db)
        .await?;
    let items: Vec<(Uuid, String, i64, i32, bool)> =
        sqlx::query_as("SELECT i.id, i.name, c.price_minor, c.tax_rate, i.counted FROM desk.item i JOIN desk.item_club c ON c.item_id = i.id WHERE c.club_id = $1 AND (c.on_hand > 6 OR NOT i.counted) ORDER BY i.id")
            .bind(club.id)
            .fetch_all(db)
            .await?;
    let actor = staff();
    for n in 0..9usize {
        let Some((item, name, price, rate, counted)) = items.get(n * 5 % items.len().max(1)) else { break };
        let (sale, at) = (Uuid::now_v7(), Utc::now() - Duration::minutes(170 - n as i64 * 19));
        let tax = (price * i64::from(*rate) + 5_000) / 10_000;
        let mut tx = db.begin().await?;
        sqlx::query("INSERT INTO desk.sale (id, club_id, point_id, kind, currency, net_minor, tax_minor, total_minor, sold_on, actor, created_at) VALUES ($1, $2, $3, 'sale', $4, $5, $6, $7, $8, $9, $10)")
            .bind(sale)
            .bind(club.id)
            .bind(desk)
            .bind(&club.currency)
            .bind(price)
            .bind(tax)
            .bind(price + tax)
            .bind(club.clock(at).date())
            .bind(&actor)
            .bind(at)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO desk.sale_line (id, sale_id, item_id, name, quantity, unit_minor, tax_minor) VALUES ($1, $2, $3, $4, 1, $5, $6)")
            .bind(Uuid::now_v7())
            .bind(sale)
            .bind(item)
            .bind(name)
            .bind(price)
            .bind(tax)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO desk.sale_payment (id, sale_id, method, amount_minor, drawer_id) VALUES ($1, $2, 'cash', $3, $4)")
            .bind(Uuid::now_v7())
            .bind(sale)
            .bind(price + tax)
            .bind(drawer)
            .execute(&mut *tx)
            .await?;
        if *counted {
            sqlx::query("INSERT INTO desk.stock_movement (id, item_id, club_id, kind, quantity, sale_id, actor, created_at) VALUES ($1, $2, $3, 'sale', -1, $4, $5, $6)").bind(Uuid::now_v7()).bind(item).bind(club.id).bind(sale).bind(&actor).bind(at).execute(&mut *tx).await?;
        }
        let on = club.clock(at).date();
        let p = Post { club: club.id, kind: "desk_sale", source: sale, on, currency: &club.currency, memo: "Desk sale", actor: &actor };
        post(&mut tx, p, &[("undeposited", None, price + tax), ("desk_sales", None, -price), ("tax", None, -tax)]).await?;
        tx.commit().await?;
    }
    Ok(())
}

/// What was sent, and what went wrong with some of it.
async fn sending(db: &PgPool) -> anyhow::Result<()> {
    sqlx::query("UPDATE messages.setup SET address = 'http://127.0.0.1:4600', links = '{\"account\": \"https://tidewater.example.com/account\", \"book\": \"https://tidewater.example.com/classes\", \"website\": \"https://tidewater.example.com\"}'")
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO messages.club_rule (club_id, sends_from, postal, phone) SELECT id, now() - interval '200 days', (12 + 30 * row_number() OVER (ORDER BY id)) || ' Harbor Street, New York, NY 10004', '+1 212 555 0134' FROM platform.club",
    )
    .execute(db)
    .await?;
    let mut tx = db.begin().await?;
    let kinds = prepare::live(&mut tx).await?;
    let members: Vec<(Uuid,)> =
        sqlx::query_as("SELECT id FROM memberships.membership WHERE state IN ('active', 'frozen') ORDER BY starts_on DESC, id LIMIT 60")
            .fetch_all(&mut *tx)
            .await?;
    for (n, (membership,)) in members.into_iter().enumerate() {
        let state: String = sqlx::query_scalar("SELECT state FROM memberships.membership WHERE id = $1").bind(membership).fetch_one(&mut *tx).await?;
        let key = if state == "frozen" { "membership_frozen" } else { "membership_started" };
        let Some(kind) = kinds.iter().find(|k| k.key == key) else { continue };
        let e = Happened {
            id: Uuid::now_v7(),
            kind: kind.event.clone(),
            occurred_at: chrono::Utc::now(),
            subject_type: "membership".into(),
            subject_id: membership,
            data: json!({}),
        };
        let Some(facts) = gather(&mut tx, kind.about, &e).await? else { continue };
        let around = prepare::around(&mut tx, facts.club).await?;
        prepare::send(&mut tx, kind, &facts, &around, Some(&e)).await?;
        let (state, why) = match n {
            n if n % 11 == 5 => ("not_sent", Some("They have not agreed to get these messages.")),
            n if n % 17 == 9 => ("came_back", Some("550 5.1.1 The mailbox does not exist.")),
            _ => ("sent", None),
        };
        sqlx::query(
            "UPDATE messages.message SET id = (lpad(to_hex((extract(epoch FROM t.at) * 1000)::bigint), 12, '0') || '70008' || left(md5($1::text), 15))::uuid, created_at = t.at, due_at = t.at, html = NULL,
               state = $3, why = $4, sent_at = CASE WHEN $3 <> 'not_sent' THEN t.at END FROM (SELECT now() - $2 * interval '7 hours' AS at) t WHERE event_id = $1 AND state <> 'not_sent'",
        )
        .bind(e.id)
        .bind(n as i32 + 1)
        .bind(state)
        .bind(why)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO messages.address_stop (id, channel, address, why, said, created_at) SELECT gen_random_uuid(), channel, address, 'came_back', why, sent_at FROM messages.message WHERE state = 'came_back' ON CONFLICT DO NOTHING",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    for (name, url, events, off) in [
        ("Books and payroll", "https://books.example.com/harbor", vec!["sale.made", "sale.returned", "payment.taken"], false),
        ("Lobby screen", "https://screen.example.com/hooks/entries", vec!["entry.let_in"], false),
        ("Old newsletter", "https://news.example.com/in", vec![], true),
    ] {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO platform.webhook_endpoint (id, name, url, events, secret, switched_off_at, created_at) VALUES ($1, $2, $3, $4, $5, CASE WHEN $6 THEN now() - interval '12 days' END, now() - interval '90 days')")
            .bind(id)
            .bind(name)
            .bind(url)
            .bind(events)
            .bind(crate::auth::secret())
            .bind(off)
            .execute(db)
            .await?;
        // Its receiver was down for a while this morning.
        sqlx::query(
            "INSERT INTO platform.webhook_delivery (id, endpoint_id, event_id, event_type, body, state, tries, due_at, finished_at, created_at)
             SELECT x.id, $1, x.event, coalesce((SELECT events[1 + x.n % cardinality(events)] FROM platform.webhook_endpoint WHERE id = $1 AND events <> '{}'), 'person.updated'),
               jsonb_build_object('id', x.event, 'type', 'sale.made', 'version', 1, 'data', '{}'::jsonb)::text, CASE WHEN x.n = 9 THEN 'failed' ELSE 'delivered' END, CASE x.n WHEN 9 THEN 8 WHEN 4 THEN 3 ELSE 1 END, x.at, x.at, x.at
             FROM (SELECT gen_random_uuid() AS id, gen_random_uuid() AS event, n, now() - n * interval '47 minutes' - CASE WHEN $2 THEN interval '12 days' ELSE interval '0' END AS at FROM generate_series(1, 26) n) x",
        )
        .bind(id)
        .bind(off)
        .execute(db)
        .await?;
        sqlx::query(
            "INSERT INTO platform.webhook_try (delivery_id, number, status, problem, took_ms, tried_at)
             SELECT d.id, n, CASE WHEN n = d.tries AND d.state = 'delivered' THEN 200 ELSE 503 END, CASE WHEN n = d.tries AND d.state = 'delivered' THEN NULL ELSE 'It answered 503 Service Unavailable.' END,
               60 + (n * 37 + extract(epoch FROM d.created_at)::bigint) % 240, d.created_at + (n - 1) * interval '6 minutes' FROM platform.webhook_delivery d, generate_series(1, d.tries) n WHERE d.endpoint_id = $1",
        )
        .bind(id)
        .execute(db)
        .await?;
    }
    Ok(())
}
