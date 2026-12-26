//! What Harbor holds about people: every table, file, queue and copy, why it is there, and what becomes of it when a
//! person is erased. The copy a person gets, erasing, the record of processing and the page in the docs are all made
//! from this one list. A part of Harbor that adds a table adds it to a list of its own here, and a test refuses a
//! table or a column that is in none.

mod billing;
mod classes;
mod desk;
mod members;
mod memberships;
mod messages;
mod moving;
pub mod page;
mod papers;
mod people;
mod platform;
pub mod stores;

use std::collections::BTreeMap;

use sqlx::{PgConnection, PgPool};

/// What something is held for. It decides how long it is kept and what the person is told about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Purpose {
    Contact,
    Family,
    Notes,
    Membership,
    Money,
    Visits,
    Classes,
    Papers,
    Health,
    Messages,
    SignIn,
    Moving,
    Log,
    Privacy,
    Company,
    Staff,
    Teams,
    /// The club's own settings and texts.
    Club,
}

pub const PURPOSES: &[Purpose] = &[
    Purpose::Contact,
    Purpose::Family,
    Purpose::Notes,
    Purpose::Membership,
    Purpose::Money,
    Purpose::Visits,
    Purpose::Classes,
    Purpose::Papers,
    Purpose::Health,
    Purpose::Messages,
    Purpose::SignIn,
    Purpose::Moving,
    Purpose::Log,
    Purpose::Privacy,
    Purpose::Company,
    Purpose::Staff,
    Purpose::Teams,
    Purpose::Club,
];

impl Purpose {
    pub fn code(self) -> &'static str {
        match self {
            Purpose::Contact => "contact",
            Purpose::Family => "family",
            Purpose::Notes => "notes",
            Purpose::Membership => "membership",
            Purpose::Money => "money",
            Purpose::Visits => "visits",
            Purpose::Classes => "classes",
            Purpose::Papers => "papers",
            Purpose::Health => "health",
            Purpose::Messages => "messages",
            Purpose::SignIn => "sign_in",
            Purpose::Moving => "moving",
            Purpose::Log => "log",
            Purpose::Privacy => "privacy",
            Purpose::Company => "company",
            Purpose::Staff => "staff",
            Purpose::Teams => "teams",
            Purpose::Club => "club",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Purpose::Contact => "Name and contact details",
            Purpose::Family => "Family and household",
            Purpose::Notes => "Notes and blocks",
            Purpose::Membership => "Memberships",
            Purpose::Money => "Bills and payments",
            Purpose::Visits => "Visits",
            Purpose::Classes => "Classes and bookings",
            Purpose::Papers => "Signed papers and files",
            Purpose::Health => "Health answers",
            Purpose::Messages => "Messages and consent",
            Purpose::SignIn => "Member sign-in",
            Purpose::Moving => "Imports and moves",
            Purpose::Log => "Audit log",
            Purpose::Privacy => "Privacy requests",
            Purpose::Company => "Companies",
            Purpose::Staff => "Staff",
            Purpose::Teams => "Teams on a hosted server",
            Purpose::Club => "The club itself",
        }
    }

    /// What it is held for, in the words a member reads.
    pub fn why(self) -> &'static str {
        match self {
            Purpose::Contact => "To know who a member is and to reach them",
            Purpose::Family => "To know who may book, pay, sign or pick up for whom",
            Purpose::Notes => "To look after a member and keep others safe",
            Purpose::Membership => "To run the membership that was agreed",
            Purpose::Money => "To bill, to take payments and to keep the books",
            Purpose::Visits => "To let people in and to know who was in the building",
            Purpose::Classes => "To run classes, courses and rentals",
            Purpose::Papers => "To show what was signed, also when there is a claim",
            Purpose::Health => "To keep a person safe while they train",
            Purpose::Messages => "To write to people the way they agreed to",
            Purpose::SignIn => "To let members see and change their own things",
            Purpose::Moving => "To bring data over from another system and check it",
            Purpose::Log => "To show who saw or changed what",
            Purpose::Privacy => "To answer requests about personal data and to show that it was done",
            Purpose::Company => "To run what a company agreed for its employees",
            Purpose::Staff => "To let staff in and give each the rights they need",
            Purpose::Teams => "To run a server that holds many teams",
            Purpose::Club => "To run the club",
        }
    }

    /// A proposal for the legal ground. The club decides, and its lawyer checks it.
    pub fn ground(self) -> &'static str {
        match self {
            Purpose::Contact | Purpose::Family | Purpose::Membership | Purpose::Classes | Purpose::SignIn => "Contract, Article 6(1)(b)",
            Purpose::Notes | Purpose::Visits | Purpose::Papers | Purpose::Moving | Purpose::Log => "Legitimate interests, Article 6(1)(f)",
            Purpose::Money | Purpose::Privacy => "Legal obligation, Article 6(1)(c)",
            Purpose::Health => "Explicit consent, Article 9(2)(a)",
            Purpose::Messages => "Contract for messages about a membership. Consent, Article 6(1)(a), for news",
            Purpose::Company | Purpose::Staff | Purpose::Teams => "Contract or legitimate interests, Article 6(1)(b) or (f)",
            Purpose::Club => "Not about a person",
        }
    }
}

/// A column and the value it gets, as SQL. Both are written in this program.
pub type Set = (&'static str, &'static str);

/// What becomes of the rows about a person when they are erased.
#[derive(Clone, Copy, Debug)]
pub enum End {
    /// They are deleted.
    Goes,
    /// They stay without the person, for the numbers in reports.
    Loose(&'static [Set]),
    /// They stay for the books with the least that is needed. The first are set at once, the others when the years are over.
    Books(&'static [Set], &'static [Set]),
    /// Signed papers and the answers beside them stay for the years the club chose for them.
    Papers,
    /// The record of the person itself. Its id stays, for the books that point at it.
    Shell,
    /// The line stays and what it says about the person is taken out.
    Log,
    /// Stays as it is, for this reason.
    Stays(&'static str),
    /// Nothing in it is about a member. Staff may be named in it.
    NotAPerson,
}

/// One table.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    pub table: &'static str,
    pub what: &'static str,
    pub purpose: Purpose,
    /// Which rows are about a person, as SQL. `$1` is the list of their ids: their own, and those of records that became one with it.
    pub of: &'static str,
    /// Rows that go into a person's copy although erasing leaves them alone, such as a family membership another person pays.
    pub see: &'static str,
    /// Which of the rows in the copy are theirs in full. Empty when that is `of`.
    pub mine: &'static str,
    /// What the copy still shows of a row that is not theirs in full. Dates, amounts and codes are always shown.
    pub also: &'static str,
    pub end: End,
    /// Columns that say something about the person.
    pub them: &'static str,
    /// Free text that staff wrote. It is the person's to see, and can name others, so somebody reads it first.
    pub free: &'static str,
    /// Who at the club did it. The person's copy says that it was staff, and no name.
    pub staff: &'static str,
    /// Something about another person, which is left out of the copy.
    pub others: &'static str,
    /// Prints and keys only Harbor needs.
    pub secret: &'static str,
    /// Codes, states, and texts the club wrote for everyone. Looked at, and not about a person.
    pub plain: &'static str,
    /// Columns that say something about the person and stay with a row that is kept. Every other one is emptied at once.
    pub keeps: &'static str,
    /// The column with the key of a file that belongs to the row.
    pub file: Option<&'static str>,
}

pub const PERSON: &str = "person_id = ANY($1)";
pub const ACCOUNT: &str = "account_id IN (SELECT id FROM billing.account WHERE person_id = ANY($1))";
/// The memberships they pay for.
pub const PAYS: &str = "membership_id IN (SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = ANY($1))";
/// The memberships that cover them.
pub const COVERS: &str = "membership_id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = ANY($1))";
pub const PAYMENT: &str = "payment_id IN (SELECT p.id FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = ANY($1))";
pub const INVOICE: &str = "invoice_id IN (SELECT i.id FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = ANY($1))";

pub const fn held(table: &'static str, what: &'static str, purpose: Purpose) -> Held {
    Held {
        table,
        what,
        purpose,
        of: "",
        see: "",
        mine: "",
        also: "",
        end: End::NotAPerson,
        them: "",
        free: "",
        staff: "",
        others: "",
        secret: "",
        plain: "",
        keeps: "",
        file: None,
    }
}

impl Held {
    pub const fn of(mut self, of: &'static str) -> Self {
        self.of = of;
        self
    }
    pub const fn see(mut self, see: &'static str) -> Self {
        self.see = see;
        self
    }
    pub const fn mine(mut self, mine: &'static str) -> Self {
        self.mine = mine;
        self
    }
    pub const fn also(mut self, columns: &'static str) -> Self {
        self.also = columns;
        self
    }
    pub const fn end(mut self, end: End) -> Self {
        self.end = end;
        self
    }
    pub const fn goes(self) -> Self {
        self.end(End::Goes)
    }
    pub const fn them(mut self, columns: &'static str) -> Self {
        self.them = columns;
        self
    }
    pub const fn free(mut self, columns: &'static str) -> Self {
        self.free = columns;
        self
    }
    pub const fn staff(mut self, columns: &'static str) -> Self {
        self.staff = columns;
        self
    }
    pub const fn others(mut self, columns: &'static str) -> Self {
        self.others = columns;
        self
    }
    pub const fn secret(mut self, columns: &'static str) -> Self {
        self.secret = columns;
        self
    }
    pub const fn plain(mut self, columns: &'static str) -> Self {
        self.plain = columns;
        self
    }
    pub const fn keeps(mut self, columns: &'static str) -> Self {
        self.keeps = columns;
        self
    }
    pub const fn file(mut self, column: &'static str) -> Self {
        self.file = Some(column);
        self
    }

    /// Every column somebody looked at.
    pub fn columns(&self) -> Vec<&'static str> {
        [self.them, self.free, self.staff, self.others, self.secret, self.plain].iter().flat_map(|c| c.split_whitespace()).collect()
    }

    /// Whether some of its rows are about a member.
    pub fn is_about_a_person(&self) -> bool {
        !self.of.is_empty() || !self.see.is_empty()
    }
}

/// The lists of all parts.
const PARTS: &[&[Held]] =
    &[people::HELD, memberships::HELD, billing::HELD, classes::HELD, desk::HELD, papers::HELD, messages::HELD, members::HELD, moving::HELD, platform::HELD];

pub fn all() -> impl Iterator<Item = &'static Held> {
    PARTS.iter().flat_map(|part| part.iter())
}

/// Which tables come first: of those that lose rows, whatever points at another or finds its rows by it. Of those that
/// stay, whatever finds its rows by one that no longer names the person afterwards.
async fn steps(db: &mut PgConnection) -> anyhow::Result<BTreeMap<&'static str, i32>> {
    let finds = |h: &Held, table: &str| h.of.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).any(|w| w == table);
    let goes: Vec<&Held> = all().filter(|h| matches!(h.end, End::Goes)).collect();
    let mut first: Vec<(&str, &str)> = Vec::new();
    for h in &goes {
        let at: Vec<(String, bool)> = sqlx::query_as(
            "SELECT DISTINCT n.nspname || '.' || t.relname, k.confdeltype = 'c' FROM pg_constraint k JOIN pg_class t ON t.oid = k.confrelid JOIN pg_namespace n ON n.oid = t.relnamespace
             WHERE k.contype = 'f' AND k.conrelid = $1::regclass",
        )
        .bind(h.table)
        .fetch_all(&mut *db)
        .await?;
        // What goes by itself with the other one can wait for it, and has to when the other one is found by it.
        let points = |o: &Held| at.iter().any(|(t, along)| t == o.table && !(*along && finds(o, h.table)));
        first.extend(goes.iter().filter(|o| o.table != h.table && (points(o) || finds(h, o.table))).map(|o| (h.table, o.table)));
    }
    let stay: Vec<&Held> = all().filter(|h| matches!(h.end, End::Loose(_) | End::Books(..))).collect();
    for h in &stay {
        let loose = stay.iter().filter(|o| o.table != h.table && matches!(o.end, End::Loose(_)) && finds(h, o.table));
        first.extend(loose.map(|o| (h.table, o.table)));
    }
    let mut steps: BTreeMap<&str, i32> = goes.iter().chain(&stay).map(|h| (h.table, 0)).collect();
    for _ in 0..=steps.len() {
        let mut moved = false;
        for (before, after) in &first {
            let least = steps[before] + 1;
            if steps[after] < least {
                steps.insert(after, least);
                moved = true;
            }
        }
        if !moved {
            return Ok(steps);
        }
    }
    anyhow::bail!("two tables of what is held about a person each have to come before the other")
}

fn sets(list: &[Set]) -> Option<String> {
    (!list.is_empty()).then(|| list.iter().map(|(column, to)| format!("{column} = {to}")).collect::<Vec<_>>().join(", "))
}

/// Tells the database what this program knows, for the function that erases. Done after each change to the database, by
/// its owner. Nothing happens in a database from before there was such a function.
pub async fn write_down(pool: &PgPool) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    let there: bool = sqlx::query_scalar("SELECT to_regclass('privacy.held') IS NOT NULL").fetch_one(&mut *tx).await?;
    if !there {
        return Ok(());
    }
    sqlx::query("LOCK TABLE privacy.held IN SHARE ROW EXCLUSIVE MODE").execute(&mut *tx).await?;
    sqlx::query("DELETE FROM privacy.held").execute(&mut *tx).await?;
    let steps = steps(&mut tx).await?;
    for h in all() {
        let (ends, now, later) = match h.end {
            End::Goes => ("goes", None, None),
            End::Loose(now) => ("loose", sets(now), None),
            End::Books(now, later) => ("books", sets(now), sets(later)),
            _ => continue,
        };
        sqlx::query("INSERT INTO privacy.held (table_name, step, of_people, ends, sets_now, sets_later, file_column) VALUES ($1, $2, $3, $4, $5, $6, $7)")
            .bind(h.table)
            .bind(steps.get(h.table).copied().unwrap_or_default())
            .bind(h.of)
            .bind(ends)
            .bind(now)
            .bind(later)
            .bind(h.file)
            .execute(&mut *tx)
            .await?;
    }
    // A table that is new since then gets the guard too.
    sqlx::query("SELECT privacy.place_guards()").execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
