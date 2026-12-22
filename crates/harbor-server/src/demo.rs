//! Tidewater: an invented group of clubs with invented members. Nobody in it is real.
//! The same size and day always give the same files.

use chrono::{Datelike, Days, Months, NaiveDate};
use harbor_core::check::Folder;
use harbor_core::format::{self, FILES};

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
    /// Adds a row and gives it the next id. Values follow the format's columns after the id.
    fn add(&mut self, file: &str, prefix: &str, values: &[&str]) -> String {
        let (_, w, n) = self.csv.iter_mut().find(|f| f.0 == file).expect("a file in the format");
        *n += 1;
        let id = format!("{prefix}-{:05}", *n);
        w.write_record(std::iter::once(id.as_str()).chain(values.iter().copied())).expect("as many values as columns");
        id
    }
    fn folder(self) -> Folder {
        let mut out: Folder = self.csv.into_iter().map(|(name, w, _)| (format!("{name}.csv"), w.into_inner().expect("writing to memory"))).collect();
        out.insert(format::MANIFEST.into(), format::manifest("tidewater-old").into_bytes());
        out
    }
}

struct Person {
    id: String,
    first: String,
}

pub fn tidewater(people: usize, mistakes: bool, today: NaiveDate) -> Folder {
    let mut d = Dice(4_600);
    let mut f = Files::new();
    let clubs: Vec<String> = [
        ("Tidewater Harbour", "America/New_York"),
        ("Tidewater North Shore", "America/New_York"),
        ("Tidewater Lakeside", "America/Chicago"),
        ("Tidewater Foundry", "America/Denver"),
    ]
    .iter()
    .map(|(name, zone)| f.add("clubs", "C", &[name, zone, "USD", "US"]))
    .collect();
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
    while made < people {
        homes += 1;
        let club = &clubs[[0, 0, 0, 1, 1, 2, 2, 3][d.roll(8)]];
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
            let id = f.add("people", "P", &[&first, last, "", &born.to_string(), category, club, "active", &joined_text]);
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

        let paid_to = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today) + Months::new(1) - Days::new(1);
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
                _ => String::new(),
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
            state != "ended" && state != "pending"
        };
        let live = if children > 0 {
            let everyone: Vec<&Person> = grown.iter().chain(&young).collect();
            let family = holds(&mut f, &mut d, 2, &everyone);
            if d.chance(25) {
                holds(&mut f, &mut d, 5, &[&young[0]]);
            }
            family
        } else {
            let mut any = false;
            for p in &grown {
                let plan = [0, 0, 1, 1, 1, 1, 3, 4][d.roll(8)];
                any |= holds(&mut f, &mut d, plan, &[p]);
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
            f.add("balances", "B", &[&payer.id, club, owed, "USD", &today.to_string()]);
        }
        if d.chance(18) {
            let day = today - Days::new(d.roll(300) as u64);
            f.add("notes", "N", &[&payer.id, d.pick(NOTES), "Front desk", &format!("{}T{:02}:{:02}:00Z", day.max(joined), 13 + d.roll(9), d.roll(60))]);
        }
    }
    if mistakes {
        let (a, club) = ("P-00001", clubs[0].as_str());
        f.add("people", "P", &["Wrong", "Birthday", "", "03/14/1988", "", club, "active", ""]);
        let bad = f.add("people", "P", &["", "Noname", "", "", "", club, "active", ""]);
        f.add("contacts", "K", &[&bad, "email", "someone@example.com", "", "", "", "", "", "", "", ""]);
        f.add("contacts", "K", &[a, "email", "not an email", "", "", "", "", "", "", "", ""]);
        f.add("contacts", "K", &[a, "email", "second.primary@example.com", "", "", "", "", "", "", "", "true"]);
        f.add("memberships", "M", &["L-00099", club, a, "active", "2024-01-01", "", "", "", "129.00", "USD"]);
        f.add("memberships", "M", &["L-00001", club, a, "active", "2024-01-01", "", "", "", "$129", "USD"]);
        f.add("payment_methods", "T", &[a, club, "demo", "4111 1111 1111 1111", "", "card", "", "", ""]);
    }
    f.folder()
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_core::check::{Known, check};

    #[test]
    fn the_demo_is_clean_and_repeatable() {
        let day = NaiveDate::from_ymd_opt(2030, 3, 31).unwrap();
        let folder = tidewater(400, false, day);
        assert_eq!(folder, tidewater(400, false, day));
        let checked = check(&folder, &Known::new()).unwrap();
        assert_eq!(checked.problems, []);
        assert_eq!(checked.files.len(), FILES.len());
    }

    #[test]
    fn its_mistakes_are_all_found() {
        let checked = check(&tidewater(50, true, NaiveDate::from_ymd_opt(2030, 3, 31).unwrap()), &Known::new()).unwrap();
        assert_eq!(checked.refused(), 7);
        assert_eq!(checked.problems.len(), 8);
    }
}
