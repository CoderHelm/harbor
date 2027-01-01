//! What a change says, in words. Dates are written as 2030-01-31 and money as 129.00 USD, and a
//! screen shows both the way its reader does.

use std::collections::{HashMap, HashSet};

use harbor_core::membership::{Cadence, Published, What};
use harbor_core::money;
use sqlx::PgConnection;
use uuid::Uuid;

use super::store::Record;
use crate::error::Result;

pub fn amount(minor: i64, currency: &str) -> String {
    format!("{} {currency}", money::format(minor, currency))
}

pub fn every(cadence: Cadence) -> &'static str {
    match cadence {
        Cadence::Once => "once",
        Cadence::Monthly => "a month",
        Cadence::Yearly => "a year",
    }
}

/// Names of people, clubs, payers, kinds of freeze and price reasons, looked up together.
#[derive(Default)]
pub struct Names {
    by_id: HashMap<Uuid, String>,
    codes: HashMap<String, String>,
}

impl Names {
    pub fn of(&self, id: Uuid) -> &str {
        self.by_id.get(&id).map_or("someone", String::as_str)
    }
    pub fn code<'a>(&'a self, code: &'a str) -> &'a str {
        self.codes.get(code).map_or(code, String::as_str)
    }

    pub async fn load(db: &mut PgConnection, records: &[Record]) -> Result<Self> {
        let mut all: HashSet<Uuid> = HashSet::new();
        for r in records {
            let mut ids: HashSet<Uuid> = HashSet::new();
            ids.extend(r.start.terms.iter().flat_map(|t| [t.club_id, t.account_id]));
            ids.extend(r.start.people.iter().map(|p| p.person_id));
            for c in &r.changes {
                match &c.details.0 {
                    What::TransferClub { from_club, club_id, account_id, .. } => ids.extend([*from_club, *club_id, *account_id]),
                    What::TransferPerson { from_person, to_person, account_id } => ids.extend([*from_person, *to_person, *account_id]),
                    What::ChangePayer { account_id } => ids.extend([*account_id]),
                    What::AddPerson { person_id, .. } | What::RemovePerson { person_id } => ids.extend([*person_id]),
                    _ => {}
                }
            }
            all.extend(ids.iter().map(|i| r.known(*i)));
            all.extend(ids);
        }
        let ids: Vec<Uuid> = all.into_iter().collect();
        let by_id = sqlx::query_as::<_, (Uuid, String)>(
            "SELECT id, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1)
             UNION ALL SELECT id, name FROM platform.club WHERE id = ANY($1)
             UNION ALL SELECT a.id, p.first_name || ' ' || p.last_name FROM billing.account a JOIN people.person p ON p.id = a.person_id WHERE a.id = ANY($1)",
        )
        .bind(ids)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
        let codes =
            sqlx::query_as::<_, (String, String)>("SELECT code, name FROM memberships.freeze_kind UNION ALL SELECT code, name FROM memberships.price_reason")
                .fetch_all(db)
                .await?
                .into_iter()
                .collect();
        Ok(Self { by_id, codes })
    }
}

/// The lower prices a published one begins with.
fn at_first(published: &Option<Published>, stays: i64, currency: &str) -> String {
    let lower = published.iter().flat_map(|p| &p.at_first);
    lower.filter_map(|p| Some(format!(" {} until {}.", amount(stays + p.amount_minor, currency), p.to?))).collect()
}

/// A short name for a kind of change, and one sentence with its details.
pub fn describe(what: &What, r: &Record, names: &Names) -> (String, String) {
    let money = |m: i64| amount(m, &r.row.currency);
    let until = |to: &Option<chrono::NaiveDate>| to.map_or("with no end date".to_string(), |d| format!("until {d}"));
    let addon = |id: &Uuid| {
        r.changes
            .iter()
            .find_map(|c| match &c.details.0 {
                What::AddAddon { addon_id, name, .. } if addon_id == id => Some(name.as_str()),
                _ => None,
            })
            .unwrap_or("an extra")
    };
    let (title, text) = match what {
        What::Freeze { until: to, code, fee_minor, once_on, .. } => {
            let fee = if *fee_minor > 0 { format!("{} {}", money(*fee_minor), if once_on.is_some() { "once" } else { "a month" }) } else { "no fee".into() };
            ("Freeze", format!("{} freeze {}, {fee}.", names.code(code), until(to)))
        }
        What::Unfreeze => ("End of freeze", "Active again.".into()),
        What::Cancel { asked_on } => ("Leaving", format!("Asked for on {asked_on}.")),
        What::BuyOut { fee_minor, .. } => ("Leaving early", format!("Leaves early for {}.", money(*fee_minor))),
        What::CoolOff => ("Taken back", "Reversed within the days allowed. Nothing is owed.".into()),
        What::ChangePlan { term, amount_minor, reason, published, .. } => (
            "Plan change",
            format!(
                "To {} at {} {}, {}.{}",
                term.plan,
                amount(*amount_minor, &term.currency),
                every(term.cadence),
                names.code(reason).to_lowercase(),
                at_first(published, *amount_minor, &term.currency)
            ),
        ),
        What::TransferClub { from_club, club_id, currency, amount_minor, published, .. } => (
            "Club move",
            format!(
                "From {} to {} at {}.{}",
                names.of(*from_club),
                names.of(*club_id),
                amount(*amount_minor, currency),
                at_first(published, *amount_minor, currency)
            ),
        ),
        What::TransferPerson { from_person, to_person, .. } => ("New holder", format!("From {} to {}.", names.of(*from_person), names.of(*to_person))),
        What::ChangePayer { account_id } => ("New payer", format!("{} pays.", names.of(*account_id))),
        What::Extend { ends_on: Some(d) } => ("New last day", format!("Runs until {d}.")),
        What::Extend { ends_on: None } => ("New last day", "Goes on with no last day.".into()),
        What::FreeDays { until } => ("Free days", format!("Nothing to pay until {until}.")),
        What::Price { amount_minor, reason, until: to, .. } => {
            let how_long = to.map_or(String::new(), |d| format!(" until {d}"));
            ("Price change", format!("{}{how_long}. {}.", money(*amount_minor), names.code(reason)))
        }
        What::AddPerson { person_id, .. } => ("Person joins", format!("{} is covered.", names.of(*person_id))),
        What::RemovePerson { person_id } => ("Person leaves", format!("{} is no longer covered.", names.of(*person_id))),
        What::AddAddon { name, amount_minor, cadence, until: to, .. } => {
            let how_long = to.map_or(String::new(), |d| format!(" until {d}"));
            ("Extra starts", format!("{name} at {} {}{how_long}.", money(*amount_minor), every(*cadence)))
        }
        What::EndAddon { addon_id } => ("Extra ends", format!("{} ends.", addon(addon_id))),
        What::StartShare { company, basis_points, until: to, .. } => {
            let how_long = to.map_or(String::new(), |d| format!(" until {d}"));
            ("Company pays", format!("{company} pays {} of the price{how_long}.", percent(*basis_points)))
        }
        What::EndShare => ("Company stops paying", "The member pays the whole price.".into()),
    };
    (title.into(), text)
}

pub fn percent(basis_points: u32) -> String {
    let text = format!("{}.{:02}", basis_points / 100, basis_points % 100);
    format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_share_reads_as_people_say_it() {
        let all = [5_000, 1_250, 3_333, 10_000, 1_005].map(super::percent);
        assert_eq!(all, ["50%", "12.5%", "33.33%", "100%", "10.05%"]);
    }
}
