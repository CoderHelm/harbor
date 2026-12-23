//! A stand-in for the system a club had before. It bills whole months ahead with cards at the same
//! provider, keeps its own book, and writes files in Harbor's import format. It knows nothing of
//! Harbor, and does whatever its staff press.

use chrono::{Datelike, Days, Months, NaiveDate};

/// The key it uses at the provider, by which its charges are told from Harbor's.
pub const KEY: &str = "old-key";

#[derive(Clone, Debug)]
pub struct Charged {
    pub first: NaiveDate,
    pub last: NaiveDate,
    pub on: NaiveDate,
    pub amount: i64,
    pub paid: bool,
    /// The provider's reference.
    pub psp: String,
}

#[derive(Clone, Debug)]
pub struct Account {
    /// The method and the payer as the provider knows them, and the last digits.
    pub token: String,
    pub shopper: String,
    pub bank: bool,
    pub last_four: String,
    pub price: i64,
    pub through: NaiveDate,
    /// Whether its runs charge this payer.
    pub on: bool,
    /// What was billed there and never paid.
    pub open: i64,
    pub charged: Vec<Charged>,
}

/// The whole month after a last day.
pub fn next_month(through: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = through + Days::new(1);
    let first = first.with_day(1).unwrap_or(first);
    (first, first + Months::new(1) - Days::new(1))
}

fn amount(minor: i64) -> String {
    format!("{}{}.{:02}", if minor < 0 { "-" } else { "" }, minor.abs() / 100, minor.abs() % 100)
}

impl Account {
    /// The month its next run would charge today.
    pub fn due(&self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        let month = next_month(self.through);
        (self.on && month.0 <= today).then_some(month)
    }

    /// A month is billed whether or not the money came, and what did not come is owed.
    pub fn bill(&mut self, c: Charged) {
        self.through = self.through.max(c.last);
        self.open += if c.paid { 0 } else { c.amount };
        self.charged.push(c);
    }
}

/// The files as it writes them today.
pub fn export(accounts: &[Account], at: &str, merchant: &str, today: NaiveDate) -> Vec<(&'static str, String)> {
    let mut people = String::from("id,first_name,last_name,birth_date\n");
    let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n");
    let mut covered = String::from("id,membership_id,person_id\n");
    let mut methods = String::from("id,payer_person_id,club_id,provider,token_ref,payer_ref,kind,label,last_four,is_default,agreed_on,merchant_account\n");
    let mut payments = String::from(
        "id,payer_person_id,club_id,membership_id,paid_on,period_from,period_to,kind,cause,result,amount,currency,payment_method_id,provider,payment_ref,merchant_account\n",
    );
    let mut balances = String::from("id,person_id,club_id,amount,currency,as_of\n");
    for (n, a) in accounts.iter().enumerate() {
        let kind = if a.bank { "bank" } else { "card" };
        people += &format!("P{n},Ada{n},Moss,1980-02-03\n");
        memberships += &format!("M{n},L1,C1,P{n},active,2030-08-01,{},{},USD\n", a.through, amount(a.price));
        covered += &format!("MP{n},M{n},P{n}\n");
        let four = &a.last_four;
        methods += &format!("T{n},P{n},C1,{at},{},{},{kind},Ending {four},{four},true,2030-08-01,{merchant}\n", a.token, a.shopper);
        for c in &a.charged {
            let result = if c.paid { "paid" } else { "declined" };
            payments += &format!(
                "C{n}-{},P{n},C1,M{n},{},{},{},{kind},recurring,{result},{},USD,T{n},{at},{},{merchant}\n",
                c.psp,
                c.on,
                c.first,
                c.last,
                amount(c.amount),
                c.psp
            );
        }
        balances += &format!("B{n},P{n},C1,{},USD,{today}\n", amount(a.open));
    }
    vec![
        ("harbor.json", "{ \"format\": \"harbor-import\", \"version\": 1, \"source\": \"old\" }".into()),
        ("clubs.csv", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\n".into()),
        ("plans.csv", "id,name,billing_cadence\nL1,One Club,monthly\n".into()),
        ("people.csv", people),
        ("memberships.csv", memberships),
        ("membership_people.csv", covered),
        ("payment_methods.csv", methods),
        ("payments.csv", payments),
        ("balances.csv", balances),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2031, m, d).unwrap()
    }

    fn account() -> Account {
        Account {
            token: "TOK0".into(),
            shopper: "SHOP0".into(),
            bank: false,
            last_four: "1000".into(),
            price: 12_900,
            through: day(2, 28),
            on: true,
            open: 0,
            charged: Vec::new(),
        }
    }

    fn march(paid: bool) -> Charged {
        Charged { first: day(3, 1), last: day(3, 31), on: day(3, 3), amount: 12_900, paid, psp: "PSP1".into() }
    }

    #[test]
    fn it_bills_a_month_once_and_only_when_it_is_on() {
        let mut a = account();
        assert_eq!(a.due(day(2, 28)), None);
        assert_eq!(a.due(day(3, 3)), Some((day(3, 1), day(3, 31))));
        a.bill(march(false));
        assert_eq!((a.due(day(3, 31)), a.open), (None, 12_900));
        assert_eq!(a.due(day(4, 1)), Some((day(4, 1), day(4, 30))));
        a.on = false;
        assert_eq!(a.due(day(4, 1)), None);
    }

    #[test]
    fn its_files_say_what_was_paid_and_every_row_fits_its_heading() {
        let mut a = account();
        a.bill(march(true));
        for (name, text) in export(&[a], "adyen", "Shop", day(3, 3)).into_iter().filter(|(name, _)| name.ends_with(".csv")) {
            let mut wide = text.lines().map(|l| l.split(',').count());
            let head = wide.next();
            assert!(wide.all(|w| Some(w) == head), "{name}: {text}");
            match name {
                "memberships.csv" => assert!(text.contains(",2031-03-31,129.00,"), "{text}"),
                "payments.csv" => assert!(text.contains("2031-03-01,2031-03-31,card,recurring,paid,129.00,"), "{text}"),
                "payment_methods.csv" => assert!(text.contains(",TOK0,SHOP0,card,Ending 1000,1000,true,"), "{text}"),
                _ => {}
            }
        }
    }
}
