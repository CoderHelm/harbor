use chrono::NaiveDate;

use super::*;
use crate::check::{Checked, Folder, Known, check};

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2030, 6, 15).unwrap()
}
fn files(list: &[(&str, &str)]) -> Folder {
    list.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())).collect()
}
fn sketches(folder: &Folder) -> (Vec<Table>, Vec<Sketch>) {
    let tables = read(folder).unwrap();
    let sketches = tables.iter().map(sketch).collect();
    (tables, sketches)
}
fn settled(mut r: Recipe) -> Recipe {
    r.defaults = Defaults {
        club: "Tidewater".into(),
        time_zone: "America/New_York".into(),
        currency: "USD".into(),
        country: "US".into(),
        cadence: "monthly".into(),
        balance_means: Some(BalanceMeans::Owed),
        provider: "demo".into(),
    };
    r
}
fn through(tables: &[Table], recipe: &Recipe) -> (Converted, Checked) {
    let made = convert(tables, recipe, today());
    let checked = check(&made.folder, &Known::new()).unwrap();
    (made, checked)
}
fn rows(c: &Checked, file: &str) -> usize {
    c.files.iter().find(|f| f.spec.name == file).map_or(0, |f| f.rows.len())
}

const WIDE: &str = "Tidewater member list\nPrinted 06/15/2030\n\n\
Member ID,First Name,Last Name,DOB,Email Address,Cell Phone,Address 1,City,State,Zip,Barcode,Household ID,Relationship,Emergency Contact Phone,Membership Type,Membership Status,Start Date,Expiration Date,Monthly Dues,Paid Through,Account Balance\n\
1001,Ada,Moss,02/03/1980,Ada@Example.com,(555) 010-1234,1 Quay St,Tidewater,NY,10001,B-77,H1,Self,555 010 9999,Family,Active,01/15/2029,,\"$1,129.00\",06/30/2030,$45.10\n\
1002,Ben,Moss,05/26/2016,,,1 Quay St,Tidewater,NY,10001,,H1,Son,555 010 9999,Junior,On Hold,03/01/2030,12/31/9999,$40.00,05/31/2030,(5.00)\n\
1003,Cy,Reed,7/4/75,cy@example.com,5550103333,,,,,,,,,Single,Cancelled,01/01/2028,01/01/2029,$80,01/01/2029,0\n\
1004,Di,Ito,12/1/1990,n/a,,,,,,,,,,,,,,,,\n";

#[test]
fn one_wide_list_becomes_people_families_plans_memberships_and_balances() {
    let (tables, sketches) = sketches(&files(&[("Members Export 2030.csv", WIDE)]));
    let recipe = guess(&sketches);
    let t = &recipe.tables[0];
    assert_eq!(t.subject, Subject::People);
    for (heading, field) in [
        ("State", "region"),
        ("Membership Status", "state"),
        ("Relationship", "family_role"),
        ("Barcode", "card_number"),
        ("Expiration Date", "ends_on"),
        ("Monthly Dues", "price"),
        ("Paid Through", "billed_through"),
        ("DOB", "birth_date"),
    ] {
        assert_eq!(t.columns.get(heading).map(String::as_str), Some(field), "{heading}");
    }
    assert!(!t.columns.contains_key("Emergency Contact Phone"));
    assert_eq!((t.dates, recipe.defaults.currency.as_str()), (DateOrder::MonthFirst, "USD"));

    let recipe = settled(recipe);
    let found = review(&sketches, &recipe, today());
    assert!(found.needs.is_empty() && found.unknown.is_empty(), "{:?} {:?}", found.needs, found.unknown);
    assert_eq!(found.examples[0].name, "Ada Moss");

    let (made, checked) = through(&tables, &recipe);
    assert_eq!(checked.problems, []);
    assert_eq!(
        ["people", "households", "household_members", "plans", "memberships", "balances", "old_ids", "clubs"].map(|f| rows(&checked, f)),
        [4, 1, 2, 3, 3, 3, 1, 1]
    );
    // Ada: email, phone, address. Ben: address. Cy: email, phone. Di: nothing.
    assert_eq!(rows(&checked, "contacts"), 6);
    let file = |n: &str| checked.files.iter().find(|f| f.spec.name == n).unwrap();
    let m = &file("memberships").rows;
    assert_eq!(
        m.iter().map(|r| (r.text("state").unwrap(), r.values["amount"].as_i64().unwrap())).collect::<Vec<_>>(),
        [("active", 112_900), ("frozen", 4_000), ("ended", 8_000)]
    );
    assert_eq!(m[1].text("ends_on"), None);
    assert_eq!(file("people").rows[2].text("birth_date"), Some("1975-07-04"));
    assert_eq!(file("balances").rows.iter().map(|r| r.values["amount"].as_i64().unwrap()).collect::<Vec<_>>(), [4_510, -500, 0]);
    // A problem can be shown at the line in the file they sent.
    assert_eq!(made.places[&("people".into(), 2)], ("Members Export 2030.csv".into(), 5));
}

#[test]
fn short_forms_and_other_words_are_understood() {
    let folder = files(&[
        (
            "Client List.csv",
            "Client #,Client Name,Contact,Cell,Emergency Email,Acct Bal,T-Shirt\n1,\"Moss, Ada\",ada@example.com,(555) 010-1234,x@example.com,45.00,S\n2,\"Reed, Cy\",cy@example.com,(555) 010-1235,y@example.com,0.00,M\n3,\"Ito, Di\",di@example.com,(555) 010-1236,z@example.com,0.00,L\n",
        ),
        (
            "Active Contracts.csv",
            "Contract No,Client #,Package,Commenced,Expires,Contract Status,Monthly Rate,Sales Rep\nK1,1,All Access,01/15/2029,,Active,89.00,Desk\nK2,2,Swim,03/01/2030,,Lapsed,49.00,Desk\n",
        ),
    ]);
    let (_, sketches) = sketches(&folder);
    let recipe = guess(&sketches);
    let got = |n: usize| recipe.tables[n].columns.iter().map(|(h, f)| (h.as_str(), f.as_str())).collect::<Vec<_>>();
    assert_eq!((recipe.tables[0].subject, recipe.tables[1].subject), (Subject::Memberships, Subject::People));
    assert_eq!(
        got(0),
        [
            ("Client #", "person_id"),
            ("Commenced", "starts_on"),
            ("Contract No", "membership_id"),
            ("Contract Status", "state"),
            ("Expires", "ends_on"),
            ("Monthly Rate", "price"),
            ("Package", "plan")
        ]
    );
    assert_eq!(got(1), [("Acct Bal", "balance"), ("Cell", "mobile"), ("Client #", "person_id"), ("Client Name", "full_name"), ("Contact", "email")]);
}

#[test]
fn several_files_are_joined_by_number_or_by_email() {
    let folder = files(&[
        (
            "customers.csv",
            "Customer ID;Name;E-mail;Date of Birth;Created\nC1;Moss, Ada;ada@example.com;13/02/1980;01/06/2029\nC2;Ben Moss;ben@example.com;26/05/2016;02/06/2029\n",
        ),
        (
            "subscriptions.csv",
            "Agreement Number;Customer Email;Product;Location;Begin Date;Billing Frequency;Price;Paid Until;Agreement Status\nA1;ADA@example.com;Swim;North;13/02/2030;Annual;1.200,50 €;12/02/2031;Live\nA2;nobody@example.com;Swim;North;13/02/2030;Annual;10,00 €;12/02/2031;Live\n",
        ),
        ("comments.csv", "Customer ID;Comment;Entered On;Staff\nC1;Likes lane 4;14/02/2030 3:45 PM;Lee\n"),
        ("locations.csv", "Location Name;Time Zone;Country\nNorth;Europe/Lisbon;Portugal\n"),
    ]);
    let (tables, sketches) = sketches(&folder);
    let mut recipe = guess(&sketches);
    assert_eq!(recipe.tables.iter().map(|t| t.subject).collect::<Vec<_>>(), [Subject::Notes, Subject::People, Subject::Clubs, Subject::Memberships]);
    assert!(recipe.tables.iter().filter(|t| t.subject != Subject::Clubs).all(|t| t.dates == DateOrder::DayFirst));
    assert_eq!(recipe.defaults.currency, "EUR");
    assert_eq!(review(&sketches, &recipe, today()).needs, []);
    recipe.defaults.time_zone = "Europe/Lisbon".into();
    let (_, checked) = through(&tables, &recipe);
    assert_eq!(["people", "memberships", "notes", "clubs", "plans"].map(|f| rows(&checked, f)), [2, 1, 1, 1, 1]);
    let m = &checked.files.iter().find(|f| f.spec.name == "memberships").unwrap().rows[0];
    assert_eq!((m.text("payer_person_id"), m.values["amount"].as_i64(), m.text("starts_on")), (Some("C1"), Some(120_050), Some("2030-02-13")));
    let n = &checked.files.iter().find(|f| f.spec.name == "notes").unwrap().rows[0];
    assert_eq!(n.text("written_at"), Some("2030-02-14T15:45:00Z"));
    assert!(checked.problems.iter().any(|p| p.message.contains("nobody@example.com")));
}

#[test]
fn their_own_words_are_asked_about_and_can_leave_a_row_out() {
    let (tables, sketches) =
        sketches(&files(&[("people.csv", "id,first name,last name,member status\n1,Ada,Moss,Active\n2,Ben,Moss,Prospect\n3,Cy,Reed,VIP\n4,Di,Ito,Active\n")]));
    let mut recipe = settled(guess(&sketches));
    let unknown = review(&sketches, &recipe, today()).unknown;
    assert_eq!(unknown.iter().map(|u| u.value.as_str()).collect::<Vec<_>>(), ["Prospect", "VIP"]);
    // Not settled: refused with a reason, never guessed.
    assert_eq!(through(&tables, &recipe).1.refused(), 2);
    recipe.values.insert("status".into(), [("prospect".to_string(), SKIP.to_string()), ("vip".into(), "active".into())].into());
    let (made, checked) = through(&tables, &recipe);
    assert_eq!((rows(&checked, "people"), checked.refused(), made.left.len()), (3, 0, 1));
    assert_eq!(made.left[0], (("people.csv".into(), 3), "Left out, because person status is \"Prospect\".".into()));
}

#[test]
fn a_person_on_two_rows_is_one_and_two_people_with_one_number_are_refused() {
    let text = "Member ID,First Name,Last Name,Email,Plan,Start,Price,Paid To\n1,Ada,Moss,,Swim,2030-01-01,10,2030-05-31\n1,Ada,Moss,ada@example.com,Gym,2030-02-01,20,2030-05-31\n2,Ben,Moss,,,,,\n2,Cy,Reed,,,,,\n";
    let (tables, sketches) = sketches(&files(&[("members.csv", text)]));
    let (_, checked) = through(&tables, &settled(guess(&sketches)));
    assert_eq!((rows(&checked, "people"), rows(&checked, "memberships"), rows(&checked, "contacts"), checked.refused()), (2, 2, 1, 1));
}

#[test]
fn an_agreement_listed_twice_is_one_only_when_both_rows_agree() {
    let checked = |first: &str, second: &str| {
        let folder = files(&[
            ("members.csv", "Member ID,First Name,Last Name,DOB\n1,Ada,Moss,1980-02-03\n2,Ben,Moss,1981-02-03\n"),
            ("agreements.csv", &format!("Agreement No,Member ID,Payer,Plan,Start,End,Paid To,Price\nA1,1,{first},50\nA1,2,{second},50\n")),
        ]);
        let (tables, sketches) = sketches(&folder);
        let mut recipe = settled(guess(&sketches));
        let columns = &mut recipe.tables.iter_mut().find(|t| t.subject == Subject::Memberships).unwrap().columns;
        columns.extend([("Payer".to_string(), "payer_id".to_string()), ("Paid To".into(), "billed_through".into())]);
        through(&tables, &recipe).1
    };
    let full = "1,Swim,2030-01-01,2030-12-31,2030-07-31";
    // What one row leaves empty is filled in from the other, the day it is paid to as well. A row without any day says nothing about them.
    let short = "1,Swim,2030-01-01,2030-12-31,";
    for (first, second) in [(full, full), (full, short), (short, full), (full, ",Swim,,,"), ("1,Swim,,,", full)] {
        let c = checked(first, second);
        assert_eq!((rows(&c, "memberships"), rows(&c, "membership_people"), c.refused(), c.unbilled.len()), (1, 2, 0, 0), "{first} and {second}");
        let m = &c.files.iter().find(|f| f.spec.name == "memberships").unwrap().rows[0];
        assert_eq!((m.text("ends_on"), m.text("billed_through")), (Some("2030-12-31"), Some("2030-07-31")), "{first} and {second}");
    }
    // Another payer, another end, another day it is paid to, and one that ends beside one that goes on: nobody knows which is right.
    let open = "1,Swim,2030-01-01,,2030-07-31";
    let others = ["2,Swim,2030-01-01,2030-12-31,2030-07-31", "1,Swim,2030-01-01,2030-06-30,2030-07-31", "1,Swim,2030-01-01,2030-12-31,2030-08-31", open];
    for (first, second) in others.into_iter().map(|o| (full, o)).chain([(open, full)]) {
        let c = checked(first, second);
        let said: Vec<_> = c.problems.iter().filter(|p| p.file == "memberships").map(|p| (p.old_id.as_deref(), p.message.as_str())).collect();
        assert_eq!((rows(&c, "memberships"), said.len(), c.unbilled.len()), (0, 2, 1), "{first} and {second}: {said:?}");
        assert!(said.iter().all(|s| s.0 == Some("A1")), "{said:?}");
        if first == open || second == open {
            assert!(said.iter().all(|s| s.1.contains("no last day") && s.1.contains("last day 2030-12-31")), "{said:?}");
        }
    }
}

#[test]
fn a_quotation_mark_that_is_never_closed_does_not_hide_the_rows_after_it() {
    let read = |text: &str| read(&files(&[("members.csv", text)]));
    let line = |text: &str| read(text).unwrap_err().0;
    // To the end of the file, and to the next value in quotes.
    assert!(line("id,name\n1,Ada\n2,\"Ben\n3,Cy\n4,Di\n").contains("line 3 "));
    assert!(line("id,name\n1,\"Ada\n2,Ben\n3,\"Reed, Cy\"\n").contains("line 2 "));
    // These lose nobody.
    for fine in [
        "id,name\n1,\"Ada\nMoss\"\n2,Ben\n",
        "id,name\n1,Ada \"Bee\" Moss\n2,5\"\n",
        "id,name\n1,\"Ada \"\"Bee\"\" Moss\"\n2,Ben\n",
        "id,name\n1,\"Ada \"Bee\" Moss\"\n2,Ben\n",
    ] {
        assert_eq!(read(fine).unwrap()[0].rows.len(), 2, "{fine}");
    }
}

#[test]
fn a_further_row_that_says_something_else_about_a_person_is_named() {
    let folder = files(&[(
        "members.csv",
        "Member ID,First Name,Last Name,Home Club,Person Status,Joined\n1,Ada,Moss,North,active,2028-01-01\n1,Ada,Moss,South,inactive,2029-02-01\n2,Ben,Reed,North,active,\n2,Ben,Reed,north,,2029-03-01\n1,Ada,Moss,,Active,2028-01-01\n",
    )]);
    let (tables, sketches) = sketches(&folder);
    let mut recipe = settled(guess(&sketches));
    recipe.tables[0].columns.extend([("Home Club", "club"), ("Person Status", "status"), ("Joined", "joined_on")].map(|(h, f)| (h.to_string(), f.to_string())));
    let (made, checked) = through(&tables, &recipe);
    // The first row is kept. Filling its blanks is nothing to say, and neither is a row without a club.
    let people = &checked.files.iter().find(|f| f.spec.name == "people").unwrap().rows;
    assert_eq!(
        people.iter().map(|p| (p.text("home_club_id"), p.text("joined_on"))).collect::<Vec<_>>(),
        [(Some("north"), Some("2028-01-01")), (Some("north"), Some("2029-03-01"))]
    );
    let why = "Ada Moss is on an earlier row too, and that one is kept. This row has the home club South and not North, the status closed and not active, the joining day 2029-02-01 and not 2028-01-01.";
    assert_eq!(made.differing.iter().map(|d| (d.0.clone(), d.1.as_str())).collect::<Vec<_>>(), [(("members.csv".into(), 3), why)]);
    assert!(!made.differing[0].2.contains("Ada"));
}

#[test]
fn two_people_with_only_the_same_name_are_not_taken_for_one() {
    let (tables, sketches) = sketches(&files(&[("members.csv", "First Name,Last Name,Phone\nAda,Moss,5550101234\nAda,Moss,5550104321\n")]));
    let recipe = settled(guess(&sketches));
    assert!(review(&sketches, &recipe, today()).needs.iter().any(|n| n.field == "person_id" && !n.must));
    let (_, checked) = through(&tables, &recipe);
    assert_eq!((rows(&checked, "people"), checked.files.iter().find(|f| f.spec.name == "people").unwrap().total), (1, 2));
}

#[test]
fn old_encodings_and_secrets() {
    let mut old = b"id,first name,last name,password,card on file\n1,Zo\xeb,Mu\xf1oz,hunter2,4111 1111 1111 1111\n".to_vec();
    let folder = Folder::from([("members.csv".to_string(), old.clone())]);
    let (tables, sketches) = sketches(&folder);
    assert_eq!(tables[0].rows[0].1[1..3], ["Zoë", "Muñoz"]);
    let kept = serde_json::to_string(&sketches).unwrap();
    assert!(!kept.contains("hunter2") && !kept.contains("4111"), "{kept}");
    old.clear();
    let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("id\tname\n1\tAda Moss\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    assert_eq!(read(&Folder::from([("m.txt".to_string(), wide)])).unwrap()[0].rows[0].1, ["1", "Ada Moss"]);
}

#[test]
fn a_recipe_is_used_again_for_next_months_files() {
    let (_, first) = sketches(&files(&[("members 2030-05.csv", "id,who,mail\n1,Ada Moss,a@example.com\n")]));
    let mut recipe = settled(guess(&first));
    recipe.source = "tidewater-old".into();
    recipe.tables[0].subject = Subject::People;
    recipe.tables[0].columns = [("id", "person_id"), ("who", "full_name"), ("mail", "email")].map(|(a, b)| (a.to_string(), b.to_string())).into();
    let (_, next) = sketches(&files(&[("members 2030-06.csv", "id,who,mail,extra\n1,Ada Moss,a@example.com,x\n")]));
    let again = reuse(&recipe, guess(&next), &next).unwrap();
    assert_eq!(
        (again.source.as_str(), &again.tables[0].columns, again.tables[0].name.as_str()),
        ("tidewater-old", &recipe.tables[0].columns, "members 2030-06.csv")
    );
    let (_, other) = sketches(&files(&[("visits.csv", "when,door\n2030-01-01,North\n")]));
    assert!(reuse(&recipe, guess(&other), &other).is_none());
}

#[test]
fn amounts_and_dates_as_people_write_them() {
    use super::convert::{money, read_date};
    for (text, wanted) in [
        ("$1,234.50", "1234.50"),
        ("(45.00)", "-45.00"),
        ("1.234,50 €", "1234.50"),
        ("12,5", "12.5"),
        ("1,234", "1234"),
        ("USD 80", "80"),
        ("-3", "-3"),
        ("£.50", "0.50"),
    ] {
        assert_eq!(money(text).as_deref(), Some(wanted), "{text}");
    }
    assert_eq!(money("free"), None);
    let day = NaiveDate::from_ymd_opt(2030, 3, 4);
    for text in [
        "2030-03-04",
        "2030/03/04",
        "03/04/2030",
        "3/4/30",
        "20300304",
        "Mar 4, 2030",
        "4-Mar-2030",
        "March 4 2030",
        "2030-03-04 10:22:00",
        "3/4/2030 12:00 AM",
    ] {
        assert_eq!(read_date(text, DateOrder::MonthFirst), day, "{text}");
    }
    assert_eq!(read_date("04.03.2030", DateOrder::DayFirst), day);
    assert_eq!(read_date("13/40/2030", DateOrder::MonthFirst), None);
}

const SHARED: &str = "Agreement ID,Payer ID,Sponsor,Percentage,Share Amount\nA1,1,,,40.00\nA1,2,,25%,\nA1,,Quayside Books,,56.75\n";

fn shared(rows: &str) -> (Recipe, Vec<Table>, Vec<Sketch>) {
    let folder = files(&[
        ("Members.csv", "Member ID,First Name,Last Name\n1,Ada,Moss\n2,Ben,Moss\n"),
        ("Agreements.csv", "Agreement ID,Member ID,Agreement Type,Start Date,Monthly Dues,Paid Through\nA1,1,Single,01/15/2029,$129.00,05/31/2030\n"),
        ("Companies.csv", "Company ID,Company Name\nK7,Quayside Books\n"),
        ("Split payers.csv", rows),
    ]);
    let (tables, sketches) = sketches(&folder);
    (settled(guess(&sketches)), tables, sketches)
}

#[test]
fn companies_and_shared_bills_are_understood() {
    let (recipe, tables, sketches) = shared(SHARED);
    let subject = |name: &str| recipe.tables.iter().find(|t| t.name == name).unwrap().subject;
    assert_eq!((subject("Companies.csv"), subject("Split payers.csv")), (Subject::Companies, Subject::Payers));
    let found = review(&sketches, &recipe, today());
    assert!(found.needs.iter().all(|n| !n.must), "{:?}", found.needs);
    let (made, checked) = through(&tables, &recipe);
    assert_eq!(checked.refused(), 0, "{:?}", checked.problems);
    let bills = crate::shares::first_bills(&checked.files);
    let of: Vec<i64> = bills["A1"].iter().map(|b| b.1).collect();
    assert_eq!(of, [4_000, 3_225, 5_675]);
    // The company is the one in the list, though this file only has its name.
    assert_eq!(rows(&checked, "companies"), 1);
    assert_eq!(made.places[&("membership_payers".into(), 3)], ("Split payers.csv".into(), 3));
}

#[test]
fn nobody_is_taken_for_the_one_who_pays_the_rest() {
    let (recipe, tables, _) = shared("Agreement ID,Payer ID,Sponsor,Percentage,Share Amount\nA1,1,,,40.00\nA1,,Quayside Books,,\n");
    let (_, checked) = through(&tables, &recipe);
    assert_eq!(rows(&checked, "memberships"), 0, "somebody has to say what the company pays");
    assert_eq!(checked.unsettled.len(), 1);
}

#[test]
fn a_column_with_bank_accounts_is_found_and_a_member_number_is_not() {
    let found = |csv: &str| super::bank_column(&read(&files(&[("m.csv", csv)])).unwrap()[0]).map(String::from);
    assert_eq!(found("id,name,iban\n1,Ada Moss,GB82 WEST 1234 5698 7654 32\n").as_deref(), Some("iban"));
    assert_eq!(found("id,name,reference\n1,Ada Moss,DE89370400440532013000\n").as_deref(), Some("reference"));
    assert_eq!(found("id,name,Account Number,ACH Type\n1,Ada Moss,000123456789,checking\n").as_deref(), Some("Account Number"));
    assert_eq!(found("id,name,Bank Account\n1,Ada Moss,12-3456-7890\n").as_deref(), Some("Bank Account"));
    for kept in [
        "id,name,Account Number\n1,Ada Moss,000123456789\n",
        "id,name,Bank Account,last visit\n1,Ada Moss,ending 4821,2030-01-04\n",
        "id,name,reference\n1,Ada Moss,DE88370400440532013000\n",
        "id,name,reference\n1,Ada Moss,ab12cd34ef56ab12cd34ef56ab12cd34\n",
    ] {
        assert_eq!(found(kept), None, "{kept}");
    }
}

#[test]
fn a_row_left_out_by_a_word_is_counted_and_a_paid_one_is_not_lost() {
    let (tables, sketches) = sketches(&files(&[
        ("members.csv", "Member ID,First Name,Last Name,DOB\n1,Ada,Moss,1980-02-03\n2,Ben,Moss,1981-02-03\n"),
        (
            "agreements.csv",
            "Agreement No,Member ID,Plan,Membership Status,Start,End,Paid To,Price\nA1,1,Swim,Active,2030-01-01,,2030-05-31,50\nA2,2,Swim,Former,2030-01-01,,,50\n\
             A3,2,Gym,Former,2029-01-01,2030-01-31,,40\nA4,1,Gym,Former,2030-01-01,,,0\nA5,1,Gym,Former,2030-01-01,,,\n",
        ),
    ]));
    let mut recipe = settled(guess(&sketches));
    recipe.values.insert("state".into(), [("former".to_string(), SKIP.to_string())].into());
    let (made, checked) = through(&tables, &recipe);
    assert_eq!((rows(&checked, "memberships"), checked.refused(), made.left.len()), (1, 0, 4));
    assert_eq!(
        made.skipped.iter().map(|s| (s.value.as_str(), s.price)).collect::<Vec<_>>(),
        [("Former", Some(5_000)), ("Former", Some(4_000)), ("Former", Some(0)), ("Former", None)]
    );
    // Paid, with no last day. The others are over, free, or name no price.
    let paid: Vec<_> = made.skipped.iter().filter_map(|s| s.paid.as_ref()).collect();
    assert_eq!(
        (paid.len(), paid[0].id.as_str(), paid[0].prices.as_slice(), paid[0].covers.as_slice()),
        (1, "A2", [5_000].as_slice(), ["2".to_string()].as_slice())
    );
}

#[test]
fn a_person_with_a_price_and_no_plan_is_not_lost() {
    let (tables, sketches) = sketches(&files(&[(
        "members.csv",
        "Member ID,First Name,Last Name,Email,Plan,Start,End,Paid To,Price\n1,Ada,Moss,,Swim,2030-01-01,,2030-05-31,10\n2,Ben,Moss,,,2030-01-01,,,45\n3,Cy,Reed,,,2030-01-01,,,0\n\
         4,Di,Ito,,,2029-01-01,2030-01-31,,45\n5,Fay,Lund,,,,,,ask at the desk\n6,Gus,Webb,,,,,,\n",
    )]));
    let (_, checked) = through(&tables, &settled(guess(&sketches)));
    assert_eq!((rows(&checked, "people"), rows(&checked, "memberships")), (6, 1));
    // Not who pays nothing, is long gone, or has no price.
    let found: Vec<_> = checked.unbilled.iter().map(|u| (u.covers.concat(), u.prices.clone())).collect();
    assert_eq!(found, [("2".to_string(), vec![4_500]), ("5".to_string(), vec![])]);
    assert!(checked.problems.iter().any(|p| p.file == "memberships" && p.message == "plan_id is empty."));
}

#[test]
fn stored_cards_payments_bills_and_free_periods_are_recognized() {
    let folder = files(&[
        ("members.csv", "Member ID,First Name,Last Name\n1,Ada,Moss\n2,Ben,Reed\n"),
        (
            "memberships.csv",
            "Agreement ID,Member ID,Plan Name,Start Date,Price,Paid Through,Payment Agreement ID\nA1,1,Swim,2029-01-01,50.00,2030-05-31T23:59:59-04:00,\nA2,2,Swim,2029-01-01,50.00,2030-05-31T04:00:00Z,W2\nA3,2,Swim,2029-01-01,50.00,2030-05-31T14:20:00Z,\n",
        ),
        (
            "payment agreements.csv",
            "ID,Member ID,Merchant Account,Shopper Reference,Stored Payment Method ID,Type,Card Brand,Last 4,Expiry,Default,Created At\nW1,1,TidewaterCards,m-1,8415000000000001,Card,Visa,4242,03/31,Yes,2028-02-01T02:30:00Z\nW2,2,TidewaterBank,m-2,,ACH,,42,,Yes,\n",
        ),
        (
            "payments.csv",
            "Transaction ID,Member ID,Agreement ID,Transaction Date,Period Start,Period End,Payment Method,Source,Status,Amount,PSP Reference\nT1,1,A1,2030-05-01,2030-05-01,2030-05-31,Visa,Recurring,Settled,50.00,NC6HT9CRT65ZGN82\nT2,2,A2,2030-05-01,2030-05-01,2030-05-31,ACH,Recurring,Refused,50.00,\n",
        ),
        ("open invoices.csv", "Invoice Number,Member ID,Invoice Date,Due Date,Amount,Open Amount\nF7,2,2030-05-01,2030-05-10,50.00,50.00\n"),
        ("free periods.csv", "Agreement ID,From Date,To Date,Price,Reason\nA1,2030-07-01,2030-07-31,0,One month free\n"),
    ]);
    let (tables, sketches) = sketches(&folder);
    let guessed = guess(&sketches);
    let subject = |name: &str| guessed.tables.iter().find(|t| t.name == name).unwrap().subject;
    assert_eq!(
        ["payment agreements.csv", "payments.csv", "open invoices.csv", "free periods.csv", "memberships.csv"].map(subject),
        [Subject::PaymentMethods, Subject::Payments, Subject::Invoices, Subject::PriceChanges, Subject::Memberships]
    );
    assert!(review(&sketches, &guessed, today()).needs.iter().any(|n| n.field == "provider" && n.must));
    let (_, checked) = through(&tables, &settled(guessed));
    let file = |name: &str| &checked.files.iter().find(|f| f.spec.name == name).unwrap().rows;
    let memberships: Vec<_> = file("memberships").iter().map(|r| (r.id.as_str(), r.text("billed_through"), r.text("payment_method_id"))).collect();
    // The third names a moment in the afternoon, which is no day to have paid through.
    assert_eq!(memberships, [("A1", Some("2030-05-31"), None), ("A2", Some("2030-05-31"), Some("W2"))]);
    assert_eq!(checked.problems.iter().filter(|p| p.message.starts_with("billed_through")).count(), 1);
    let ways: Vec<_> = file("payment_methods")
        .iter()
        .map(|r| ["token_ref", "payer_ref", "kind", "label", "last_four", "expires_on", "agreed_on"].map(|c| r.text(c).unwrap_or_default().to_string()))
        .collect();
    assert_eq!(
        ways,
        [
            ["8415000000000001", "m-1", "card", "Visa ending 4242", "4242", "2031-03-31", "2028-01-31"],
            // Nothing from the provider, so its own number stands in until it is proved.
            ["W2", "m-2", "bank", "Ending 0042", "0042", "", ""],
        ]
    );
    let payments: Vec<_> =
        file("payments").iter().map(|r| ["kind", "cause", "result", "membership_id"].map(|c| r.text(c).unwrap_or_default().to_string())).collect();
    assert_eq!(payments, [["card", "recurring", "paid", "A1"], ["bank", "recurring", "declined", "A2"]]);
    assert_eq!((file("invoices")[0].values["open"].as_i64(), file("price_changes")[0].values["amount"].as_i64()), (Some(5_000), Some(0)));
}

#[test]
fn every_row_about_money_is_loaded_or_named() {
    let folder = files(&[
        ("members.csv", "Member ID,First Name,Last Name\n1,Ada,Moss\n2,Ben,Reed\n3,Cy,Ito\n"),
        (
            "memberships.csv",
            "Agreement ID,Member ID,Plan Name,Start Date,Price,Paid Through\nA1,1,Swim,2029-01-01,50.00,2030-05-31\nA1,1,Swim,2029-01-01,50.00,2030-05-31\nA2,2,Swim,2029-01-01,50.00,2030-05-31\n",
        ),
        (
            "payment agreements.csv",
            // W1 twice and the same, W2 with another card, W3 with a blank, and one card for two payers.
            "ID,Member ID,Merchant Account,Shopper Reference,Stored Payment Method ID,Type,Last 4,Default\n\
             W1,1,Cards,m-1,8415000000000001,Card,4242,Yes\nW1,1,Cards,m-1,8415000000000001,Card,4242,Yes\n\
             W2,2,Cards,m-2,8415000000000002,Card,1111,Yes\nW2,2,Cards,m-2,8415000000000009,Card,1881,Yes\n\
             W3,3,Cards,m-3,8415000000000003,Card,0005,Yes\nW3,3,Cards,m-3,8415000000000003,Card,0005,\n\
             W4,1,Cards,m-1,8415000000000004,Card,4444,No\nW5,3,Cards,m-3,8415000000000004,Card,4444,No\n",
        ),
        (
            "payments.csv",
            // Two that look the same and have no number, and one number with two amounts.
            "Transaction ID,Member ID,Agreement ID,Transaction Date,Period Start,Period End,Payment Method,Source,Status,Amount\n\
             ,1,A1,2030-05-01,2030-05-01,2030-05-31,Visa,Recurring,Settled,50.00\n,1,A1,2030-05-01,2030-05-01,2030-05-31,Visa,Recurring,Settled,50.00\n\
             T2,2,A2,2030-05-01,2030-05-01,2030-05-31,Visa,Recurring,Settled,50.00\nT2,2,A2,2030-05-01,2030-05-01,2030-05-31,Visa,Recurring,Settled,55.00\n\
             T3,2,A2,2030-04-01,2030-04-01,2030-04-30,Visa,Recurring,Settled,50.00\n",
        ),
        ("balances.csv", "Member ID,Account Balance\n1,45.00\n2,10.00\n2,12.00\n3,5.00\n3,5.00\n"),
    ]);
    let (tables, sketches) = sketches(&folder);
    let (made, checked) = through(&tables, &settled(guess(&sketches)));

    let mut sent: Vec<(String, u64)> = tables.iter().flat_map(|t| t.rows.iter().map(|r| (t.name.clone(), r.0))).collect();
    let from = |file: &str, line: u64| made.places.get(&(file.to_string(), line)).cloned();
    let mut told: Vec<(String, u64)> = checked.files.iter().flat_map(|f| f.rows.iter().filter_map(|r| from(f.spec.name, r.line))).collect();
    told.extend(checked.problems.iter().filter(|p| p.severity == crate::check::Severity::Refused).filter_map(|p| from(&p.file, p.line?)));
    told.extend(made.left.iter().map(|l| l.0.clone()));
    for list in [&mut sent, &mut told] {
        list.sort();
        list.dedup();
    }
    assert_eq!(told, sent);

    let ids = |file: &str| checked.files.iter().find(|f| f.spec.name == file).unwrap().rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    let line = |table: &str, line: u64| (table.to_string(), line);
    assert_eq!((ids("memberships"), ids("payment_methods"), ids("payments")), (vec!["A1".into(), "A2".into()], vec!["W1".into()], vec!["T3".into()]));
    assert_eq!(ids("balances").len(), 1);
    assert_eq!(made.left.iter().map(|l| l.0.clone()).collect::<Vec<_>>(), [line("memberships.csv", 3), line("payment agreements.csv", 3)]);
}
