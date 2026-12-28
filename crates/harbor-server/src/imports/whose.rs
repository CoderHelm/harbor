//! Which clubs a refused row is about. It holds up those and no other, so when it cannot be told,
//! nothing is said and the row holds up every club.

use std::collections::{BTreeSet, HashMap, HashSet};

use harbor_core::check::{Checked, Row};
use harbor_core::format::HARBOR_SOURCE;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::Result;

/// Clubs by their ids in the files, or by Harbor's own for one that the source does not know.
type Clubs = BTreeSet<String>;

/// The rows of a file, loaded and refused.
fn rows<'a>(checked: &'a Checked, file: &'a str) -> impl Iterator<Item = &'a Row> {
    let loaded = checked.files.iter().filter(move |f| f.spec.name == file).flat_map(|f| &f.rows);
    loaded.chain(checked.refused_rows.iter().filter(move |r| r.0 == file).map(|r| &r.1))
}

/// Columns that name whoever pays.
fn payer(file: &str) -> Option<&'static str> {
    match file {
        "memberships" | "payment_methods" | "invoices" | "payments" => Some("payer_person_id"),
        "balances" => Some("person_id"),
        _ => None,
    }
}

/// The company that pays, for the files where one can.
fn company<'a>(file: &str, r: &'a Row) -> Option<&'a str> {
    match file {
        "payment_methods" => r.text("payer_company_id"),
        "balances" | "membership_payers" => r.text("company_id"),
        _ => None,
    }
}

/// What the refused rows lead to, from the files and from Harbor.
#[derive(Default)]
struct Known {
    /// The members of a household, for the households that matter here.
    households: HashMap<String, HashSet<String>>,
    /// Clubs and payers. A membership that moved has the old club and the new one.
    memberships: HashMap<String, (Clubs, HashSet<String>)>,
    invoices: HashMap<String, (Clubs, HashSet<String>)>,
    sessions: HashMap<String, Clubs>,
    /// Where they pay for something.
    pays: HashMap<String, Clubs>,
    /// Where they belong and where they are covered.
    goes: HashMap<String, Clubs>,
    /// Where a company pays for something.
    companies: HashMap<String, Clubs>,
}

fn put(into: &mut HashMap<String, Clubs>, key: &str, club: Option<&str>) {
    if let Some(club) = club {
        into.entry(key.into()).or_default().insert(club.into());
    }
}

const CLUB: &str =
    "coalesce((SELECT k.source_key FROM platform.import_record k WHERE k.source = $1 AND k.file = 'clubs' AND k.target_id = x.club LIMIT 1), x.club::text)";

/// Pairs of a source id and a club, for the ids of one file.
async fn clubs(db: &mut PgConnection, source: &str, file: &str, keys: Vec<&str>, from: &str) -> Result<Vec<(String, String)>> {
    let sql = format!(
        "SELECT DISTINCT r.source_key, {CLUB} FROM platform.import_record r JOIN LATERAL ({from}) x ON x.club IS NOT NULL
         WHERE r.source = $1 AND r.file = $2 AND r.source_key = ANY($3)"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(source).bind(file).bind(keys).fetch_all(db).await?)
}

/// The people a membership or a household in Harbor leads to, by their ids in the source.
async fn people(db: &mut PgConnection, source: &str, file: &str, keys: Vec<&str>, from: &str) -> Result<Vec<(String, String)>> {
    let sql = format!(
        "SELECT DISTINCT r.source_key, p.source_key FROM platform.import_record r JOIN LATERAL ({from}) x ON true
         JOIN platform.import_record p ON p.source = $1 AND p.file = 'people' AND p.target_id = x.person
         WHERE r.source = $1 AND r.file = $2 AND r.source_key = ANY($3)"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(source).bind(file).bind(keys).fetch_all(db).await?)
}

impl Known {
    async fn read(db: &mut PgConnection, checked: &Checked, refused: &[(&str, &Row)]) -> Result<Self> {
        let source = checked.source.as_str();
        let mut known = Self::default();
        let named = |column: &str| refused.iter().filter_map(|(_, r)| r.text(column)).map(String::from).collect::<HashSet<String>>();
        let own = |file: &str| refused.iter().filter(|(f, _)| *f == file).map(|(_, r)| r.id.clone()).collect::<Vec<String>>();

        // A bill may be for a membership at another club than its own.
        let mut invoices = named("invoice_id");
        invoices.extend(own("invoices"));
        let mut memberships = named("membership_id");
        memberships.extend(own("memberships"));
        for r in rows(checked, "invoices").filter(|r| invoices.contains(&r.id)) {
            let (clubs, of) = known.invoices.entry(r.id.clone()).or_default();
            clubs.extend(r.text("club_id").map(String::from));
            of.extend(r.text("membership_id").map(String::from));
            memberships.extend(r.text("membership_id").map(String::from));
        }
        for r in rows(checked, "memberships").filter(|r| memberships.contains(&r.id)) {
            let (clubs, payers) = known.memberships.entry(r.id.clone()).or_default();
            clubs.extend(r.text("club_id").map(String::from));
            payers.extend(r.text("payer_person_id").map(String::from));
        }
        for r in rows(checked, "membership_payers") {
            if let (Some(m), Some(p)) = (r.text("membership_id").filter(|m| memberships.contains(*m)), r.text("person_id")) {
                known.memberships.entry(m.into()).or_default().1.insert(p.into());
            }
        }
        let companies: HashSet<String> = refused.iter().filter_map(|(file, r)| company(file, r)).map(String::from).collect();
        for file in ["payment_methods", "balances"] {
            for r in rows(checked, file) {
                if let Some(c) = company(file, r).filter(|c| companies.contains(*c)) {
                    put(&mut known.companies, c, r.text("club_id"));
                }
            }
        }
        let paid = "SELECT a.club_id AS club FROM billing.account a WHERE a.company_id = r.target_id";
        for (key, club) in clubs(db, source, "companies", companies.iter().map(String::as_str).collect(), paid).await? {
            put(&mut known.companies, &key, Some(&club));
        }
        let keys = || memberships.iter().map(String::as_str).collect::<Vec<_>>();
        for (key, club) in clubs(db, source, "memberships", keys(), "SELECT m.club_id AS club FROM memberships.membership m WHERE m.id = r.target_id").await? {
            known.memberships.entry(key).or_default().0.insert(club);
        }
        let paid = "SELECT a.person_id AS person FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = r.target_id
                    UNION SELECT a.person_id FROM billing.split s JOIN billing.account a ON a.id = s.account_id WHERE s.membership_id = r.target_id";
        for (key, person) in people(db, source, "memberships", keys(), paid).await? {
            known.memberships.entry(key).or_default().1.insert(person);
        }

        let mut households = named("household_id");
        households.extend(own("households"));
        for (file, column, id) in [("households", "primary_person_id", "id"), ("household_members", "person_id", "household_id")] {
            for r in rows(checked, file) {
                let of = if id == "id" { Some(r.id.as_str()) } else { r.text(id) };
                if let (Some(of), Some(person)) = (of.filter(|h| households.contains(*h)), r.text(column)) {
                    known.households.entry(of.into()).or_default().insert(person.into());
                }
            }
        }
        let live = "SELECT h.primary_person_id AS person FROM people.household h WHERE h.id = r.target_id
                    UNION SELECT m.person_id FROM people.household_member m WHERE m.household_id = r.target_id AND m.left_on IS NULL";
        for (key, person) in people(db, source, "households", households.iter().map(String::as_str).collect(), live).await? {
            known.households.entry(key).or_default().insert(person);
        }

        let sessions = named("session_id");
        for r in rows(checked, "class_sessions").filter(|r| sessions.contains(&r.id)) {
            put(&mut known.sessions, &r.id, r.text("club_id"));
        }
        let held = "SELECT s.club_id AS club FROM bookings.session s WHERE s.id = r.target_id";
        for (key, club) in clubs(db, source, "class_sessions", sessions.iter().map(String::as_str).collect(), held).await? {
            put(&mut known.sessions, &key, Some(&club));
        }

        let mut persons: HashSet<String> =
            ["person_id", "payer_person_id", "primary_person_id", "from_person_id", "to_person_id"].into_iter().flat_map(named).collect();
        persons.extend(own("people"));
        persons.extend(known.memberships.values().flat_map(|m| m.1.iter().cloned()));
        persons.extend(known.households.values().flatten().cloned());
        let mut covers: HashMap<&str, Vec<&str>> = HashMap::new();
        for r in rows(checked, "membership_people") {
            if let (Some(m), Some(p)) = (r.text("membership_id"), r.text("person_id").filter(|p| persons.contains(*p))) {
                covers.entry(m).or_default().push(p);
            }
        }
        for file in ["memberships", "payment_methods", "balances", "invoices", "payments"] {
            let column = payer(file).unwrap_or_default();
            for r in rows(checked, file) {
                if let Some(p) = r.text(column).filter(|p| persons.contains(*p)) {
                    put(&mut known.pays, p, r.text("club_id"));
                }
                for p in covers.get(r.id.as_str()).filter(|_| file == "memberships").into_iter().flatten() {
                    put(&mut known.goes, p, r.text("club_id"));
                }
            }
        }
        for r in rows(checked, "people").filter(|r| persons.contains(&r.id)) {
            put(&mut known.goes, &r.id, r.text("home_club_id"));
        }
        let keys = || persons.iter().map(String::as_str).collect::<Vec<_>>();
        for (key, club) in clubs(db, source, "people", keys(), "SELECT a.club_id AS club FROM billing.account a WHERE a.person_id = r.target_id").await? {
            put(&mut known.pays, &key, Some(&club));
        }
        let there = "SELECT p.home_club_id AS club FROM people.person p WHERE p.id = r.target_id
                     UNION SELECT m.club_id FROM memberships.membership_person c JOIN memberships.membership m ON m.id = c.membership_id WHERE c.person_id = r.target_id";
        for (key, club) in clubs(db, source, "people", keys(), there).await? {
            put(&mut known.goes, &key, Some(&club));
        }
        Ok(known)
    }

    fn person(&self, key: &str) -> Option<Clubs> {
        let all: Clubs = self.pays.get(key).into_iter().chain(self.goes.get(key)).flatten().cloned().collect();
        Some(all).filter(|c| !c.is_empty())
    }

    /// Everybody's clubs, or nothing when those of one of them cannot be told.
    fn everyone<'a>(&self, people: impl IntoIterator<Item = &'a str>) -> Option<Clubs> {
        let mut all = Clubs::new();
        for p in people {
            all.extend(self.person(p)?);
        }
        Some(all).filter(|c| !c.is_empty())
    }

    fn membership(&self, key: &str) -> Option<Clubs> {
        let (clubs, payers) = self.memberships.get(key).filter(|m| !m.0.is_empty())?;
        Some(clubs.iter().chain(payers.iter().filter_map(|p| self.pays.get(p)).flatten()).cloned().collect())
    }

    fn of(&self, file: &str, r: &Row) -> Option<Clubs> {
        match file {
            "clubs" => (!r.id.is_empty()).then(|| Clubs::from([r.id.clone()])),
            // They belong to all clubs.
            "plans" | "class_types" | "coaches" | "companies" => None,
            "people" => self.person(&r.id),
            "households" => self.everyone(r.text("primary_person_id").into_iter().chain(self.households.get(&r.id).into_iter().flatten().map(String::as_str))),
            "household_members" => {
                let others = self.households.get(r.text("household_id")?)?;
                self.everyone(others.iter().map(String::as_str).chain([r.text("person_id")?]))
            }
            "relationships" => self.everyone([r.text("from_person_id")?, r.text("to_person_id")?]),
            "membership_people" | "freezes" | "price_changes" => self.membership(r.text("membership_id")?),
            "membership_payers" => {
                let mut all = self.membership(r.text("membership_id")?)?;
                all.extend(r.text("person_id").and_then(|p| self.pays.get(p)).into_iter().flatten().cloned());
                all.extend(company(file, r).and_then(|c| self.companies.get(c)).into_iter().flatten().cloned());
                Some(all)
            }
            "class_bookings" => self.sessions.get(r.text("session_id")?).cloned(),
            _ if r.values.contains_key("club_id") => {
                let mut all = Clubs::from([r.text("club_id")?.to_string()]);
                // One bill for two clubs, and a payer of two, are about both.
                all.extend(payer(file).and_then(|c| r.text(c)).and_then(|p| self.pays.get(p)).into_iter().flatten().cloned());
                all.extend(company(file, r).and_then(|c| self.companies.get(c)).into_iter().flatten().cloned());
                let bills = r.text("invoice_id").into_iter().chain((file == "invoices").then_some(r.id.as_str())).filter_map(|i| self.invoices.get(i));
                let mut memberships: HashSet<&str> = r.text("membership_id").into_iter().chain((file == "memberships").then_some(r.id.as_str())).collect();
                for (clubs, of) in bills {
                    all.extend(clubs.iter().cloned());
                    memberships.extend(of.iter().map(String::as_str));
                }
                all.extend(memberships.into_iter().filter_map(|m| self.memberships.get(m)).flat_map(|m| m.0.iter().cloned()));
                Some(all)
            }
            _ => self.person(r.text("person_id")?),
        }
    }
}

/// Notes for every refused row of an import which clubs it is about. All problems of one line of the
/// files that were sent are one thing to look at, so they get the clubs of all of them.
pub(super) async fn note(db: &mut PgConnection, batch: Uuid, checked: &Checked) -> Result<()> {
    if checked.source == HARBOR_SOURCE {
        return Ok(());
    }
    let problems: Vec<(i64, String, Option<i64>, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT id, file, line, coalesce(their_file, file), coalesce(their_line, line, -id), source_key FROM platform.import_problem WHERE batch_id = $1 AND severity = 'refused'",
    )
    .bind(batch)
    .fetch_all(&mut *db)
    .await?;
    if problems.is_empty() {
        return Ok(());
    }
    let mut at: HashMap<(&str, i64), Option<&Row>> = problems.iter().filter_map(|p| Some(((p.1.as_str(), p.2?), None))).collect();
    let loaded = checked.files.iter().flat_map(|f| f.rows.iter().map(|r| (f.spec.name, r)));
    for (file, row) in loaded.chain(checked.refused_rows.iter().map(|(f, r)| (*f, r))) {
        if let Some(place) = at.get_mut(&(file, row.line as i64)) {
            *place = Some(row);
        }
    }
    // A price that a complete export no longer has is on no line. Harbor knows its membership.
    let gone: Vec<&str> = problems.iter().filter(|p| p.1 == "price_changes" && p.2.is_none()).filter_map(|p| p.5.as_deref()).collect();
    let gone: HashMap<String, Row> = sqlx::query_as::<_, (String, String)>(
        "SELECT r.source_key, m.source_key FROM platform.import_record r JOIN memberships.brought_price b ON b.id = r.target_id
         JOIN platform.import_record m ON m.source = r.source AND m.file = 'memberships' AND m.target_id = b.membership_id
         WHERE r.source = $1 AND r.file = 'price_changes' AND r.source_key = ANY($2)",
    )
    .bind(&checked.source)
    .bind(gone)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .map(|(id, membership)| (id.clone(), Row { line: 0, id, values: [("membership_id".to_string(), json!(membership))].into_iter().collect() }))
    .collect();
    let mut refused: Vec<(&str, &Row)> = at.iter().filter_map(|((file, _), row)| Some((*file, (*row)?))).collect();
    refused.extend(gone.values().map(|r| ("price_changes", r)));
    let known = Known::read(db, checked, &refused).await?;

    let mut lines: HashMap<(&str, i64), Option<Clubs>> = HashMap::new();
    for (_, file, line, their_file, their_line, id) in &problems {
        let row = match line {
            Some(l) => at.get(&(file.as_str(), *l)).copied().flatten(),
            None => id.as_deref().filter(|_| file == "price_changes").and_then(|id| gone.get(id)),
        };
        let clubs = row.and_then(|r| known.of(file, r));
        let all = lines.entry((their_file, *their_line)).or_insert_with(|| Some(Clubs::new()));
        *all = all.take().zip(clubs).map(|(mut a, b)| {
            a.extend(b);
            a
        });
    }
    let told: Vec<Value> =
        problems.iter().filter_map(|(id, _, _, file, line, _)| Some(json!({ "id": id, "keys": lines.get(&(file.as_str(), *line))?.as_ref()? }))).collect();
    for chunk in told.chunks(5_000) {
        sqlx::query("UPDATE platform.import_problem p SET club_keys = t.keys FROM jsonb_to_recordset($1) t(id bigint, keys text[]) WHERE p.id = t.id")
            .bind(Value::Array(chunk.to_vec()))
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}
