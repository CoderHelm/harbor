//! Tidewater: an invented group of clubs with invented members. Nobody in it is real.
//! The same size and day always give the same files.

use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use harbor_core::check::Folder;
use harbor_core::format::{self, FILES};
use harbor_core::shares::billed::NEVER;
use serde_json::json;
use sqlx::PgPool;

use crate::app::App;
use crate::db::fixed;
use crate::error::{Error, Result};
use crate::imports::{self, Import};
use crate::memberships::today_in;
use crate::{billing, content, demo_desk, demo_faces, demo_memberships, demo_staff, developer, schedule};

/// What the invented files say they come from.
pub const SOURCE: &str = "tidewater-old";
/// The club that has not moved to Harbor yet.
pub const NOT_MOVED: &str = "Tidewater North Shore";
/// The same for an invented person who was added at the desk and is in no file.
pub const DESK: &str = "tidewater-desk";
pub(crate) const CLUBS: &[(&str, &str)] = &[
    ("Tidewater Harbour", "America/New_York"),
    ("Tidewater North Shore", "America/New_York"),
    ("Tidewater Lakeside", "America/Chicago"),
    ("Tidewater Foundry", "America/Denver"),
];

const FIRST: &[&str] = &[
    "Ada", "Amara", "Anton", "Beatriz", "Caleb", "Chidi", "Clara", "Dario", "Delia", "Elif", "Emeka", "Esme", "Farah", "Felix", "Greta", "Hana", "Hugo",
    "Imani", "Ines", "Jonas", "Junia", "Kai", "Keiko", "Lena", "Leo", "Linnea", "Mateo", "Mira", "Nadia", "Niko", "Noor", "Odile", "Omar", "Petra", "Quinn",
    "Rafael", "Rosa", "Sana", "Silas", "Soren", "Tala", "Theo", "Uma", "Viktor", "Wren", "Yara", "Yusuf", "Zadie",
];
const LAST: &[&str] = &[
    "Abara",
    "Almeida",
    "Ashdown",
    "Bellweather",
    "Brandt",
    "Calloway",
    "Castellan",
    "Dahl",
    "Demir",
    "Eastwick",
    "Ferreira",
    "Fenwick",
    "Galloway",
    "Haddad",
    "Hartley",
    "Ibarra",
    "Ito",
    "Jansen",
    "Kaplan",
    "Kowalczyk",
    "Larkspur",
    "Lindqvist",
    "Marchetti",
    "Mbeki",
    "Moss",
    "Nakagawa",
    "Novak",
    "Okafor",
    "Oyelaran",
    "Pascoe",
    "Petrov",
    "Quill",
    "Ramaswamy",
    "Rowntree",
    "Saltmarsh",
    "Santoro",
    "Seaborne",
    "Tanaka",
    "Thackeray",
    "Underhill",
    "Vance",
    "Varga",
    "Whitlock",
    "Yilmaz",
    "Zeller",
];
const STREETS: &[&str] = &["Harbour Row", "Lantern Street", "Pilot Lane", "Quay Road", "Saltbox Way", "Tern Avenue", "Windlass Court"];
const NOTES: &[&str] = &[
    "Prefers a call to an email.",
    "Asked about swim lessons for the spring.",
    "Has a locker on the second floor.",
    "Training for a first triathlon in June.",
    "Lost a water bottle, blue with a white cap.",
    "Happy to be contacted about the masters group.",
    "Needs step free access to the pool.",
];

/// The day the invented data is for: the day at the club where it begins last, so nothing lies ahead of the day anywhere.
pub fn day_at(now: DateTime<Utc>) -> NaiveDate {
    days_at(now).into_iter().min().unwrap_or_else(|| today_in("UTC", now))
}

/// The day it is at each club. A copy tells the same as another one only while none of them changes.
pub fn days_at(now: DateTime<Utc>) -> Vec<NaiveDate> {
    CLUBS.iter().map(|(_, zone)| today_in(zone, now)).collect()
}

/// Puts all of Tidewater into this database.
pub async fn fill(app: &App, people: usize, mistakes: bool) -> Result<Import> {
    let import = clubs(app, people, mistakes, true).await?;
    if import.state == "done" {
        demo_staff::coach(&app.pool).await?;
    }
    Ok(import)
}

/// Whether Tidewater's clubs are in this database.
pub async fn was_filled(pool: &PgPool) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.import_record WHERE source = $1 AND file = 'clubs')").bind(SOURCE).fetch_one(pool).await?)
}

/// Its clubs and members, and its staff where they are wanted.
pub async fn clubs(app: &App, people: usize, mistakes: bool, staff: bool) -> Result<Import> {
    let folder = tidewater_now(people, mistakes);
    // Each step is on the heap, so whoever waits for all of them does not carry the largest on the stack.
    let actor = json!({ "kind": "command", "name": "Command line" });
    let import = Box::pin(imports::run_folder(app, &folder, "Tidewater demo", false, &actor)).await?;
    if import.state != "done" {
        return Ok(import);
    }
    if staff {
        demo_staff::load(&app.pool).await?;
    }
    // Before the stories of the members, because a plan without a published price cannot be sold or changed to.
    Box::pin(content::demo::prices(app)).await?;
    if !mistakes {
        Box::pin(demo_memberships::more(app, staff)).await?;
    }
    demo_faces::add(&app.pool).await?;
    Box::pin(demo_desk::front_desk(app)).await?;
    Box::pin(billing::demo::fill(app)).await?;
    demo_desk::asks_about_bills(&app.pool).await?;
    Box::pin(schedule::demo::seed(app)).await?;
    if staff {
        Box::pin(developer::demo::add(&app.pool)).await?;
    }
    // It adds its editor and its approver where they are not among the staff.
    Box::pin(content::demo::tidewater(app)).await?;
    // What the invented past holds sets nothing off. What happens from here on does.
    sqlx::query("UPDATE platform.outbox_event SET routed_at = now() WHERE routed_at IS NULL").execute(&app.pool).await?;
    Ok(import)
}

/// Hundreds of invented clubs, written straight into an empty database. It goes round the rules of the tables, which only a
/// superuser may.
pub async fn large(pool: &PgPool, people: usize) -> Result<()> {
    let used: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.club) OR EXISTS (SELECT 1 FROM people.person)").fetch_one(pool).await?;
    if used {
        return Err(Error::conflict("There are clubs or people in this database. The large demo needs an empty one."));
    }
    let mut db = pool.acquire().await?;
    // All of it is one transaction, so a run that stops leaves nothing behind.
    // Classes are most of the work. A few people need only a few weeks of them.
    let (busy, back, ahead) = if people < 100_000 { (2, 1, 1) } else { (26, 8, 2) };
    let sql = format!(
        "SET large.people = {people}; SET large.busy = {busy}; SET large.back = {back}; SET large.ahead = {ahead}; SET large.bills = 2;\n{}",
        include_str!("demo_large.sql")
    );
    sqlx::raw_sql(fixed(sql)).execute(&mut *db).await?;
    demo_faces::add(pool).await?;
    sqlx::raw_sql("VACUUM (PARALLEL 0, ANALYZE)").execute(&mut *db).await?;
    Ok(())
}

/// Refuses a database that holds a club or a person who is not Tidewater's, so an install
/// with real members can never be run as a demo.
pub async fn only_invented(pool: &PgPool) -> Result<()> {
    let (real,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.club t WHERE t.name <> ALL($2) OR NOT EXISTS
             (SELECT 1 FROM platform.import_record r WHERE r.source = $1 AND r.file = 'clubs' AND r.target_id = t.id))
           OR EXISTS (SELECT 1 FROM people.person t WHERE NOT EXISTS
             (SELECT 1 FROM platform.import_record r WHERE r.source IN ($1, $3) AND r.file = 'people' AND r.target_id = t.id))",
    )
    .bind(SOURCE)
    .bind(CLUBS.iter().map(|c| c.0).collect::<Vec<_>>())
    .bind(DESK)
    .fetch_one(pool)
    .await?;
    if real {
        return Err(Error::conflict("This database holds a club or people that are not the invented ones, so Harbor will not run it as a demo."));
    }
    Ok(())
}

/// A small repeatable number source. Not for secrets.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % sides as u64) as usize
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.roll(from.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.roll(100) < percent
    }
}

struct Files {
    csv: Vec<(&'static str, csv::Writer<Vec<u8>>, usize)>,
}

impl Files {
    fn new() -> Self {
        let csv = FILES
            .iter()
            .map(|f| {
                let mut w = csv::Writer::from_writer(Vec::new());
                w.write_record(f.columns.iter().map(|c| c.name)).expect("writing to memory");
                (f.name, w, 0)
            })
            .collect();
        Self { csv }
    }
    /// Adds a row and gives it the next id. Values follow the format's columns after the id, and
    /// those left out at the end stay empty.
    fn add(&mut self, file: &str, prefix: &str, values: &[&str]) -> String {
        let (_, w, n) = self.csv.iter_mut().find(|f| f.0 == file).expect("a file in the format");
        *n += 1;
        let id = format!("{prefix}-{:05}", *n);
        let columns = format::FILES.iter().find(|f| f.name == file).map_or(0, |f| f.columns.len());
        let empty = columns.saturating_sub(values.len() + 1);
        w.write_record(std::iter::once(id.as_str()).chain(values.iter().copied()).chain(std::iter::repeat_n("", empty))).expect("as many values as columns");
        id
    }
    fn folder(self) -> Folder {
        let mut out: Folder = self.csv.into_iter().map(|(name, w, _)| (format!("{name}.csv"), w.into_inner().expect("writing to memory"))).collect();
        out.insert(format::MANIFEST.into(), format::manifest(SOURCE).into_bytes());
        out
    }
}

struct Person {
    id: String,
    first: String,
}

pub fn tidewater(people: usize, mistakes: bool, today: NaiveDate) -> Folder {
    written(people, mistakes, |_| today)
}

/// The same as of this moment, where each club has its own day.
pub fn tidewater_now(people: usize, mistakes: bool) -> Folder {
    let now = chrono::Utc::now();
    written(people, mistakes, |zone| today_in(zone, now))
}

fn written(people: usize, mistakes: bool, today_at: impl Fn(&str) -> NaiveDate) -> Folder {
    let mut d = Dice(4_600);
    let mut f = Files::new();
    let clubs: Vec<String> = CLUBS.iter().map(|(name, zone)| f.add("clubs", "C", &[name, zone, "USD", "US"])).collect();
    // Name, words, cadence, commitment, notice, people, price in cents
    let plans: Vec<(String, i64, usize)> = [
        ("All Clubs", "Every club, every day, with pool and courts.", "monthly", "12", "30", 1, 18_900),
        ("One Club", "Your home club, every day.", "monthly", "", "30", 1, 12_900),
        ("Family", "Two adults and their children at one club.", "monthly", "12", "30", 5, 28_900),
        ("Off Peak", "Weekdays between ten and four.", "monthly", "", "14", 1, 7_900),
        ("Annual", "All clubs, paid once a year.", "yearly", "12", "30", 1, 189_000),
        ("Junior Swim Team", "Coached swimming three times a week.", "monthly", "", "14", 1, 14_500),
    ]
    .iter()
    .map(|(name, about, cadence, stay, notice, covers, price)| {
        (f.add("plans", "L", &[name, about, cadence, stay, notice, &covers.to_string()]), *price, *covers)
    })
    .collect();

    let mut made = 0;
    let mut homes = 0;
    // Memberships that two people pay for, with who pays first, the other, and the club.
    let mut shared: Vec<(String, String, String, String)> = Vec::new();
    while made < people {
        homes += 1;
        let home = [0, 0, 0, 1, 1, 2, 2, 3][d.roll(8)];
        let (club, today) = (&clubs[home], today_at(CLUBS[home].1));
        let last = d.pick(LAST);
        // More people joined lately than long ago, as in a club that is growing.
        let ago = d.roll(60).min(d.roll(60)) as u32;
        let joined = today - Months::new(ago) - Days::new(d.roll(27) as u64);
        let joined_text = joined.to_string();
        let shape = d.roll(10);
        let adults = if shape < 5 { 1 } else { 2 };
        let children = if shape < 7 { 0 } else { 1 + d.roll(3) };
        let person = |f: &mut Files, d: &mut Dice, child: bool| {
            let first = d.pick(FIRST).to_string();
            let years = if child { 4 + d.roll(13) } else { 24 + d.roll(48) } as i32;
            let born = NaiveDate::from_ymd_opt(today.year() - years, 1 + d.roll(12) as u32, 1 + d.roll(28) as u32).unwrap_or(today);
            let category = if child {
                "junior"
            } else if years >= 65 {
                "senior"
            } else {
                ""
            };
            // In one home nobody wrote down a birth date, and staff said that they are adults.
            let (born, adult) = if homes == 3 && !child { (String::new(), "true") } else { (born.to_string(), "") };
            let id = f.add("people", "P", &[&first, last, "", &born, adult, category, club, "active", &joined_text]);
            Person { id, first }
        };
        let grown: Vec<Person> = (0..adults).map(|_| person(&mut f, &mut d, false)).collect();
        let young: Vec<Person> = (0..children).map(|_| person(&mut f, &mut d, true)).collect();
        made += adults + children;
        let payer = &grown[0];
        for (n, p) in grown.iter().enumerate() {
            let email = format!("{}.{}{}@example.com", p.first, last, homes).to_lowercase();
            f.add("contacts", "K", &[&p.id, "email", &email, "", "", "", "", "", "", "", "true"]);
            if n == 0 || d.chance(60) {
                // 555-0100 to 555-0199 are set aside for made up numbers.
                let phone = format!("+1{}55501{:02}", 200 + d.roll(700), d.roll(100));
                f.add("contacts", "K", &[&p.id, "phone", &phone, "mobile", "", "", "", "", "", "", "true"]);
            }
        }
        let street = format!("{} {}", 1 + d.roll(240), d.pick(STREETS));
        f.add("contacts", "K", &[&payer.id, "address", "", "home", &street, "", "Tidewater", "", &format!("{:05}", 10_000 + d.roll(900)), "US", "true"]);
        if d.chance(70) {
            f.add("old_ids", "X", &[&payer.id, "card", &format!("TW{:07}", 1_000_000 + homes * 7)]);
        }
        if adults + children > 1 {
            let home = f.add("households", "H", &[&format!("{last} household"), &payer.id]);
            for (n, p) in grown.iter().enumerate() {
                f.add("household_members", "HM", &[&home, &p.id, if n == 0 { "primary" } else { "partner" }, &joined_text, ""]);
            }
            for child in &young {
                f.add("household_members", "HM", &[&home, &child.id, "child", &joined_text, ""]);
                for (n, p) in grown.iter().enumerate() {
                    if n == 0 && !d.chance(97) {
                        break;
                    }
                    f.add("relationships", "R", &[&p.id, &child.id, "guardian", "", "", ""]);
                }
            }
            if adults == 2 {
                f.add("relationships", "R", &[&grown[0].id, &grown[1].id, "partner", "", "", ""]);
            }
        }

        let paid_to = paid_to(today);
        let holds = |f: &mut Files, d: &mut Dice, plan: usize, covered: &[&Person]| {
            let (plan_id, price, _) = &plans[plan];
            // Some joined when the price was lower and still pay it.
            let price = if ago > 24 && d.chance(60) { price * 9 / 10 / 100 * 100 } else { *price };
            let amount = format!("{}.{:02}", price / 100, price % 100);
            let fate = d.roll(100);
            let mut starts = joined;
            let (state, ends) = if ago == 0 && fate < 12 {
                starts = today + Days::new(1 + d.roll(20) as u64);
                ("pending", None)
            } else if ago > 2 && fate < 16 {
                let gone = (joined + Months::new(1 + d.roll(ago as usize) as u32)).min(today - Days::new(1 + d.roll(20) as u64));
                ("ended", Some(gone))
            } else if fate < 21 {
                ("frozen", None)
            } else if fate < 24 {
                ("active", Some(today + Days::new(2 + d.roll(50) as u64)))
            } else {
                ("active", None)
            };
            let ends_text = ends.map(|e| e.to_string()).unwrap_or_default();
            let stay = if plan == 0 || plan == 2 || plan == 4 { (starts + Months::new(12)).to_string() } else { String::new() };
            // A year is billed up to the day before the next one begins.
            let year_to = || (1..=6).map(|n| starts + Months::new(12 * n) - Days::new(1)).find(|d| *d >= today).unwrap_or(paid_to);
            let billed = match (state, plan) {
                ("active" | "frozen", 4) => year_to().to_string(),
                ("active" | "frozen", _) => paid_to.to_string(),
                ("pending", _) => NEVER.into(),
                _ => ends_text.clone(),
            };
            let m = f.add("memberships", "M", &[plan_id, club, &payer.id, state, &starts.to_string(), &ends_text, &stay, &billed, &amount, "USD"]);
            for (n, p) in covered.iter().enumerate() {
                f.add("membership_people", "MP", &[&m, &p.id, if n == 0 { "holder" } else { "covered" }, "", &ends_text]);
            }
            if state == "frozen" {
                let from = (today - Days::new(3 + d.roll(40) as u64)).max(joined);
                let to = if d.chance(75) { (today + Days::new(5 + d.roll(70) as u64)).to_string() } else { String::new() };
                f.add("freezes", "F", &[&m, &from.to_string(), &to, d.pick(&["Travel", "Injury", "Moving house", ""])]);
            }
            (state != "ended" && state != "pending").then_some(m)
        };
        let live = if children > 0 {
            let everyone: Vec<&Person> = grown.iter().chain(&young).collect();
            let family = holds(&mut f, &mut d, 2, &everyone);
            if d.chance(25) {
                holds(&mut f, &mut d, 5, &[&young[0]]);
            }
            if let (Some(m), Some(other), 0) = (&family, grown.get(1), homes % 4) {
                shared.push((m.clone(), payer.id.clone(), other.id.clone(), club.clone()));
            }
            family.is_some()
        } else {
            let mut any = false;
            for p in &grown {
                let plan = [0, 0, 1, 1, 1, 1, 3, 4][d.roll(8)];
                any |= holds(&mut f, &mut d, plan, &[p]).is_some();
            }
            any
        };
        if d.chance(96) {
            let card = d.chance(85);
            let label = if card {
                format!("{} ending {:04}", d.pick(&["Visa", "Mastercard"]), d.roll(10_000))
            } else {
                format!("Bank account ending {:04}", d.roll(10_000))
            };
            let last_day = if card { (paid_to + Months::new(d.roll(40) as u32) - Months::new(1)).to_string() } else { String::new() };
            f.add(
                "payment_methods",
                "T",
                &[
                    &payer.id,
                    "",
                    club,
                    "demo",
                    &format!("tok_demo_{homes}"),
                    &format!("payer_demo_{homes}"),
                    if card { "card" } else { "bank" },
                    &label,
                    &last_day,
                    "true",
                ],
            );
        }
        if live && d.chance(7) {
            let owed = if d.chance(70) { "129.00" } else { "-45.50" };
            // The last club asks at the door about what is overdue, so what is owed there is from a while ago.
            let as_of = if home == CLUBS.len() - 1 { today - Days::new(40) } else { today };
            f.add("balances", "B", &[&payer.id, "", club, owed, "USD", &as_of.to_string()]);
        }
        if d.chance(18) {
            let day = today - Days::new(d.roll(300) as u64);
            f.add("notes", "N", &[&payer.id, d.pick(NOTES), "Front desk", &format!("{}T{:02}:{:02}:00Z", day.max(joined), 13 + d.roll(9), d.roll(60))]);
        }
    }
    for (n, (membership, first, other, club)) in shared.iter().enumerate() {
        let part = if n % 2 == 0 { ["amount", "100.00", "USD", ""] } else { ["percent", "", "", "50"] };
        f.add("membership_payers", "MB", &[membership, other, "", part[0], part[1], part[2], part[3], "", "", "Paid by both parents"]);
        f.add("membership_payers", "MB", &[membership, first, "", "rest", "", "", "", "", "", ""]);
        let (token, payer) = (format!("tok_demo_other_{n}"), format!("payer_demo_other_{n}"));
        f.add("payment_methods", "T", &[other, "", club, "demo", &token, &payer, "card", &format!("Visa ending {:04}", 1_200 + n), "", "true"]);
    }
    if mistakes {
        let (a, club) = ("P-00001", clubs[0].as_str());
        f.add("people", "P", &["Wrong", "Birthday", "", "03/14/1988", "", "", club, "active", ""]);
        let bad = f.add("people", "P", &["", "Noname", "", "", "", "", club, "active", ""]);
        f.add("contacts", "K", &[&bad, "email", "someone@example.com", "", "", "", "", "", "", "", ""]);
        f.add("contacts", "K", &[a, "email", "not an email", "", "", "", "", "", "", "", ""]);
        f.add("contacts", "K", &[a, "email", "second.primary@example.com", "", "", "", "", "", "", "", "true"]);
        f.add("memberships", "M", &["L-00099", club, a, "active", "2024-01-01", "", "", "", "129.00", "USD"]);
        f.add("memberships", "M", &["L-00001", club, a, "active", "2024-01-01", "", "", "", "$129", "USD"]);
        f.add("payment_methods", "T", &[a, "", club, "demo", "4111 1111 1111 1111", "", "card", "", "", ""]);
    }
    f.folder()
}

/// The last day of the month, up to which everybody is billed.
fn paid_to(today: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today) + Months::new(1) - Days::new(1)
}

/// What a small invented club, Saltmarsh, would get out of its old system: a wide list of
/// people and a list of agreements, with that system's own headings and a few mistakes.
pub fn old_system(today: NaiveDate) -> Folder {
    let mut d = Dice(7_100);
    let sheet = |headings: &[&str]| {
        let mut w = csv::Writer::from_writer(Vec::new());
        w.write_record(headings).expect("writing to memory");
        w
    };
    let mut people = sheet(&["Member No", "First", "Surname", "DOB", "E-mail", "Mobile", "Street", "Town", "Zip", "Joined", "Site", "Key Fob", "T-Shirt Size"]);
    let mut agreements =
        sheet(&["Agreement No", "Member No", "Package", "Start", "End", "Agreement Status", "Monthly Rate", "Paid Through", "Site", "Sold By"]);
    let day = |d: NaiveDate| d.format("%m/%d/%Y").to_string();
    const SITE: &str = "Saltmarsh Swim and Racquet";
    for n in 0..160 {
        let number = (20_110 + n * 3).to_string();
        let (first, last) = (d.pick(FIRST), d.pick(LAST));
        let years = 18 + d.roll(56) as i32;
        let born = NaiveDate::from_ymd_opt(today.year() - years, 1 + d.roll(12) as u32, 1 + d.roll(28) as u32).unwrap_or(today);
        let joined = today - Days::new(20 + d.roll(2_400) as u64);
        // Two rows a person has to look at: a date that is none, and an address that is none.
        let born = if n == 41 { "13/32/1986".into() } else { day(born) };
        let email = if n == 97 { "ask at desk".into() } else { format!("{first}.{last}{n}@example.com").to_lowercase() };
        let phone = format!("({}) 555-01{:02}", 200 + d.roll(700), d.roll(100));
        let street = format!("{} {}", 1 + d.roll(180), d.pick(STREETS));
        let zip = format!("{:05}", 10_000 + d.roll(900));
        let fob = format!("SM{:05}", 40_000 + n * 13);
        people
            .write_record([&number, first, last, &born, &email, &phone, &street, "Saltmarsh", &zip, &day(joined), SITE, &fob, d.pick(&["S", "M", "L", "XL"])])
            .expect("as many values as headings");
        let (package, rate) = [("Racquets", "$96.00"), ("Swim", "$74.00"), ("Swim and Racquets", "$139.00"), ("Weekday", "$52.00")][d.roll(4)];
        let (status, end) = match d.roll(12) {
            0 => ("Cancelled", day(today - Days::new(1 + d.roll(15) as u64))),
            1 => ("On Hold", String::new()),
            _ => ("Active", String::new()),
        };
        let paid = if end.is_empty() { day(paid_to(today)) } else { end.clone() };
        // One agreement is for a member the list does not have.
        let member = if n == 120 { "99999" } else { &number };
        agreements
            .write_record([&format!("A{}", 5_000 + n), member, package, &day(joined), &end, status, rate, &paid, SITE, "Front desk"])
            .expect("as many values as headings");
    }
    [("Member list.csv", people), ("Agreements.csv", agreements)].map(|(name, w)| (name.to_string(), w.into_inner().expect("writing to memory"))).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_core::check::{Known, Severity, check};
    use harbor_core::shares::billed;

    fn known(day: NaiveDate) -> Known {
        let mut known = Known::new();
        billed::made_on(&mut known, day);
        known
    }

    #[test]
    fn the_demo_is_clean_and_repeatable() {
        let day = NaiveDate::from_ymd_opt(2030, 3, 31).unwrap();
        let folder = tidewater(400, false, day);
        assert_eq!(folder, tidewater(400, false, day));
        let checked = check(&folder, &known(day)).unwrap();
        assert_eq!(checked.problems, []);
        assert_eq!(checked.files.len(), FILES.len());
        let shared = harbor_core::shares::first_bills(&checked.files).values().filter(|b| b.len() == 2).count();
        assert!(shared > 3, "some families share a bill");
    }

    #[test]
    fn what_somebody_owes_is_dated_by_the_day_at_their_club() {
        let now = "2030-04-01T05:30:00Z".parse().unwrap();
        let folder = written(1_200, false, |zone| today_in(zone, now));
        let mut days = std::collections::BTreeSet::new();
        for row in csv::Reader::from_reader(&folder["balances.csv"][..]).deserialize::<std::collections::BTreeMap<String, String>>() {
            let row = row.unwrap();
            days.insert((row["club_id"].clone(), row["as_of"].clone()));
        }
        let days: Vec<_> = days.iter().map(|(club, day)| (&**club, &**day)).collect();
        assert_eq!(days, [("C-00001", "2030-04-01"), ("C-00002", "2030-04-01"), ("C-00003", "2030-04-01"), ("C-00004", "2030-02-19")]);
    }

    #[test]
    fn the_old_system_is_understood_and_its_mistakes_found() {
        use harbor_core::bring;
        let day = NaiveDate::from_ymd_opt(2030, 3, 31).unwrap();
        let tables = bring::read(&old_system(day)).unwrap();
        let sketches: Vec<_> = tables.iter().map(bring::sketch).collect();
        let mut recipe = bring::guess(&sketches);
        recipe.source = "saltmarsh".into();
        let d = &mut recipe.defaults;
        (d.time_zone, d.country, d.cadence) = ("America/New_York".into(), "US".into(), "monthly".into());
        let review = bring::review(&sketches, &recipe, day);
        assert!(review.needs.iter().all(|n| !n.must), "{:?}", review.needs);
        let made = bring::convert(&tables, &recipe, day);
        assert_eq!(made.left, []);
        let checked = check(&made.folder, &known(day)).unwrap();
        // Everybody in the old system is loaded or named as a problem, and so is every agreement.
        let refused = |name: &str| {
            let file = checked.files.iter().find(|f| f.spec.name == name).unwrap();
            let missing: Vec<_> = checked
                .problems
                .iter()
                .filter(|p| p.file == name && p.severity == Severity::Refused)
                .map(|p| (p.old_id.as_deref().unwrap(), &*p.message))
                .collect();
            assert_eq!((file.total, file.rows.len()), (160, 160 - missing.len()), "{name}");
            missing
        };
        assert_eq!(refused("people"), [("20233", "birth_date is not a date like 2030-01-31.")]);
        assert_eq!(
            refused("memberships"),
            [
                // Its member is the one refused above.
                ("A5041", "payer_person_id points at \"20233\", which is not in people.csv or was refused there."),
                ("A5120", "payer_person_id points at \"99999\", which is not in people.csv or was refused there."),
            ]
        );
        // The line a person opens in their own file.
        assert_eq!(made.places[&("people".into(), 43)], ("Member list.csv".into(), 43));
        assert_eq!(made.places[&("memberships".into(), 122)], ("Agreements.csv".into(), 122));
        assert!(checked.problems.iter().any(|p| p.file == "contacts" && p.old_id.as_deref() == Some("20401-email")), "{:?}", checked.problems);
    }

    #[test]
    fn its_mistakes_are_all_found() {
        let day = NaiveDate::from_ymd_opt(2030, 3, 31).unwrap();
        let checked = check(&tidewater(50, true, day), &known(day)).unwrap();
        assert_eq!(checked.refused(), 7);
        assert_eq!(checked.problems.len(), 8);
    }
}
