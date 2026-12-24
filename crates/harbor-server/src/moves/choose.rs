//! Bringing only some people: whom that pulls in, and why.

use std::collections::{HashMap, HashSet};

use harbor_core::check::Checked;
use harbor_core::moving::{Comes, Link, Split, Tie, together};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::classes;
use super::owner::Stand;
use crate::error::{Error, Result};

/// Who to bring, by their keys in the current system. Several kinds add up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Chosen {
    pub clubs: Vec<String>,
    pub plans: Vec<String>,
    pub people: Vec<String>,
    /// Family of the ones chosen who stay behind. Never somebody who pays for them.
    pub leave_out: Vec<String>,
}

impl Chosen {
    pub fn is_empty(&self) -> bool {
        self.clubs.is_empty() && self.plans.is_empty() && self.people.is_empty()
    }
}

pub fn in_words(tie: Tie, other: &str) -> String {
    match tie {
        Tie::PaidBy => format!("Pays for {other}"),
        Tie::PaysFor => format!("Paid for by {other}"),
        Tie::SameMembership => format!("On the same membership as {other}"),
        Tie::LookedAfterBy => format!("Looks after {other}"),
        Tie::SameHousehold => format!("Same household as {other}"),
    }
}

pub fn split_refused(s: &Split, name: impl Fn(&str) -> String) -> Error {
    let (comes, left) = (name(&s.comes), name(&s.left_out));
    Error::invalid("leave_out", format!("{left} cannot stay behind while {comes} comes. The reason: {}.", in_words(s.tie, &comes)))
}

/// The ties between the people of a folder.
fn links(checked: &Checked) -> Vec<Link> {
    let rows = |name: &str| checked.files.iter().find(|f| f.spec.name == name).map(|f| f.rows.as_slice()).unwrap_or_default();
    let mut out = Vec::new();
    let mut tie = |from: &str, to: &str, tie| {
        if from != to {
            out.push(Link { from: from.into(), to: to.into(), tie });
        }
    };
    let mut covered: HashMap<&str, Vec<&str>> = HashMap::new();
    for r in rows("membership_people") {
        if let (Some(m), Some(p)) = (r.text("membership_id"), r.text("person_id")) {
            covered.entry(m).or_default().push(p);
        }
    }
    for r in rows("memberships") {
        let (Some(payer), Some(people)) = (r.text("payer_person_id"), covered.get(r.id.as_str())) else { continue };
        for p in people {
            tie(p, payer, Tie::PaidBy);
            tie(payer, p, Tie::PaysFor);
        }
    }
    let mut homes: HashMap<&str, Vec<&str>> = HashMap::new();
    for r in rows("household_members").iter().filter(|r| r.text("left_on").is_none()) {
        if let (Some(h), Some(p)) = (r.text("household_id"), r.text("person_id")) {
            homes.entry(h).or_default().push(p);
        }
    }
    for home in homes.values() {
        for a in home {
            home.iter().for_each(|b| tie(a, b, Tie::SameHousehold));
        }
    }
    for r in rows("relationships").iter().filter(|r| matches!(r.text("kind"), Some("guardian" | "payer"))) {
        if let (Some(a), Some(b)) = (r.text("from_person_id"), r.text("to_person_id")) {
            tie(b, a, Tie::LookedAfterBy);
        }
    }
    out
}

/// Everyone in a folder who comes, by their key there.
pub fn in_folder(checked: &Checked, chosen: &Chosen) -> std::result::Result<Vec<Comes>, Split> {
    let rows = |name: &str| checked.files.iter().find(|f| f.spec.name == name).map(|f| f.rows.as_slice()).unwrap_or_default();
    let mut start = chosen.people.clone();
    let clubs: HashSet<&str> = chosen.clubs.iter().map(String::as_str).collect();
    let plans: HashSet<&str> = chosen.plans.iter().map(String::as_str).collect();
    start.extend(rows("people").iter().filter(|r| r.text("home_club_id").is_some_and(|c| clubs.contains(c))).map(|r| r.id.clone()));
    let picked = rows("memberships")
        .iter()
        .filter(|r| r.text("club_id").is_some_and(|c| clubs.contains(c)) || r.text("plan_id").is_some_and(|p| plans.contains(p)))
        .filter_map(|r| r.text("payer_person_id"));
    start.extend(picked.map(Into::into));
    together(&start, &chosen.leave_out.iter().cloned().collect(), &links(checked))
}

/// Marks every row that is not about the people who come.
pub fn narrow(checked: &Checked, chosen: &Chosen, out: &mut HashMap<&'static str, HashMap<String, Stand>>) -> Result<()> {
    let names: HashMap<&str, String> = checked
        .files
        .iter()
        .filter(|f| f.spec.name == "people")
        .flat_map(|f| &f.rows)
        .map(|r| (r.id.as_str(), format!("{} {}", r.text("first_name").unwrap_or_default(), r.text("last_name").unwrap_or_default())))
        .collect();
    let comes = in_folder(checked, chosen).map_err(|s| split_refused(&s, |id| names.get(id).cloned().unwrap_or_else(|| id.into())))?;
    if comes.is_empty() {
        return Err(Error::invalid("chosen", "Nobody in these files fits what you chose."));
    }
    let comes: HashSet<&str> = comes.iter().map(|c| c.id.as_str()).collect();
    let mut memberships: HashSet<&str> = HashSet::new();
    let mut households: HashSet<&str> = HashSet::new();
    let mut plans: HashSet<&str> = HashSet::new();
    let mut clubs: HashSet<&str> = HashSet::new();
    let mut packs: HashSet<&str> = HashSet::new();
    let has = |set: &HashSet<&str>, v: Option<&str>| v.is_some_and(|v| set.contains(v));
    for f in &checked.files {
        for r in &f.rows {
            match f.spec.name {
                "people" if comes.contains(r.id.as_str()) => clubs.extend(r.text("home_club_id")),
                "households" if has(&comes, r.text("primary_person_id")) => drop(households.insert(&r.id)),
                "memberships" if has(&comes, r.text("payer_person_id")) => {
                    memberships.insert(&r.id);
                    plans.extend(r.text("plan_id"));
                    clubs.extend(r.text("club_id"));
                }
                "payment_methods" | "invoices" | "payments" if has(&comes, r.text("payer_person_id")) => clubs.extend(r.text("club_id")),
                "balances" if has(&comes, r.text("person_id")) => clubs.extend(r.text("club_id")),
                "packs" if has(&comes, r.text("person_id")) => {
                    packs.insert(&r.id);
                    clubs.extend(r.text("club_id"));
                }
                "pack_clubs" if has(&packs, r.text("pack_id")) => clubs.extend(r.text("club_id")),
                _ => {}
            }
        }
    }
    for f in &checked.files {
        let stands = out.entry(f.spec.name).or_default();
        for r in &f.rows {
            let comes = match f.spec.name {
                "clubs" => clubs.contains(r.id.as_str()),
                "plans" => plans.contains(r.id.as_str()),
                "people" => comes.contains(r.id.as_str()),
                "households" => households.contains(r.id.as_str()),
                "household_members" => has(&households, r.text("household_id")) && has(&comes, r.text("person_id")),
                "relationships" => has(&comes, r.text("from_person_id")) && has(&comes, r.text("to_person_id")),
                "memberships" => memberships.contains(r.id.as_str()),
                "membership_people" | "freezes" | "price_changes" => has(&memberships, r.text("membership_id")),
                "pack_clubs" => has(&packs, r.text("pack_id")),
                "payment_methods" | "invoices" | "payments" => has(&comes, r.text("payer_person_id")),
                // Classes come for a whole club, never for some of its members.
                name if classes::kind(name).is_some() => false,
                _ => has(&comes, r.text("person_id")),
            };
            if !comes {
                stands.insert(r.id.clone(), Stand::NotChosen);
            }
        }
    }
    Ok(())
}

/// Everyone who comes when these people of a club are moved, from what Harbor holds.
pub async fn in_harbor(
    db: &mut PgConnection,
    club: Uuid,
    people: &[Uuid],
    plans: &[Uuid],
    leave_out: &[Uuid],
) -> Result<std::result::Result<Vec<Comes>, Split>> {
    let ties: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "WITH pays AS (SELECT id AS membership_id, account_id FROM memberships.membership UNION SELECT s.membership_id, s.account_id FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id
           WHERE s.ends_on IS NULL OR s.ends_on >= platform.today(m.club_id))
         SELECT p.person_id, a.person_id, 'paid_by' FROM memberships.membership_person p JOIN memberships.membership m ON m.id = p.membership_id
           JOIN pays s ON s.membership_id = m.id JOIN billing.account a ON a.id = s.account_id WHERE a.person_id <> p.person_id AND m.state <> 'ended' AND p.ends_on IS NULL
         UNION SELECT a.person_id, p.person_id, 'pays_for' FROM memberships.membership_person p JOIN memberships.membership m ON m.id = p.membership_id
           JOIN pays s ON s.membership_id = m.id JOIN billing.account a ON a.id = s.account_id WHERE a.person_id <> p.person_id AND m.state <> 'ended' AND p.ends_on IS NULL
         UNION SELECT x.person_id, y.person_id, 'same_membership' FROM memberships.membership_person x JOIN memberships.membership_person y USING (membership_id)
           JOIN memberships.membership m ON m.id = membership_id WHERE x.person_id <> y.person_id AND m.state <> 'ended' AND x.ends_on IS NULL AND y.ends_on IS NULL
         UNION SELECT x.person_id, y.person_id, 'same_household' FROM people.household_member x JOIN people.household_member y USING (household_id)
           WHERE x.person_id <> y.person_id AND x.left_on IS NULL AND y.left_on IS NULL
         UNION SELECT to_person_id, from_person_id, 'looked_after_by' FROM people.relationship WHERE kind IN ('guardian', 'payer') AND (ends_on IS NULL OR ends_on >= (SELECT platform.today($1)))",
    )
    .bind(club)
    .fetch_all(&mut *db)
    .await?;
    let mut links = Vec::with_capacity(ties.len());
    for (from, to, tie) in ties {
        links.push(Link { from: from.to_string(), to: to.to_string(), tie: serde_json::from_value(tie.into())? });
    }
    let on_plans: Vec<Uuid> = sqlx::query_scalar(
        // Where a company pays, the members are chosen, so that nobody on a plan is left out without a word.
        "SELECT DISTINCT coalesce(a.person_id, p.person_id) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         LEFT JOIN memberships.membership_person p ON p.membership_id = m.id AND p.ends_on IS NULL AND a.person_id IS NULL
         WHERE m.club_id = $1 AND m.plan_id = ANY($2) AND m.state <> 'ended' AND coalesce(a.person_id, p.person_id) IS NOT NULL",
    )
    .bind(club)
    .bind(plans)
    .fetch_all(&mut *db)
    .await?;
    let start: Vec<String> = people.iter().chain(&on_plans).map(Uuid::to_string).collect();
    Ok(together(&start, &leave_out.iter().map(Uuid::to_string).collect(), &links))
}
