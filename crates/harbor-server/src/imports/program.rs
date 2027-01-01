//! What a program may load by itself. What Harbor charges somebody changes only when a person looked at the files,
//! so a load by a key, or a delivery, is stopped before it writes anything about a club that Harbor may charge.

use std::collections::{BTreeSet, HashSet};

use harbor_core::check::{Checked, Folder, Row};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use super::twice::Listed;
use super::{Counts, Links, table};
use crate::db::fixed;
use crate::error::{Error, Result};

/// Files that change what somebody pays, for whom, or with which card.
const PAID_BY: [&str; 8] = ["plans", "memberships", "membership_people", "membership_payers", "freezes", "price_changes", "payment_methods", "balances"];
/// The parts of a bill that somebody else pays, with their memberships.
const PARTS: &str = "(SELECT id, membership_id FROM billing.split UNION ALL SELECT id, membership_id FROM memberships.membership_share)";
/// What a load is refused with when it needs a person.
const KIND: &str = "needs_person";

pub(super) fn matters(file: &str) -> bool {
    PAID_BY.contains(&file)
}

fn of_membership(file: &str) -> &'static str {
    if file == "membership_payers" { PARTS } else { table(file) }
}

/// The clubs a load needs a person for, by name.
#[derive(Default)]
pub(crate) struct Clubs {
    charged: BTreeSet<String>,
    /// Those that are new, and those that nobody has decided about and where Harbor has charged nobody.
    nobody_said: BTreeSet<String>,
}

impl Clubs {
    pub(crate) fn of(counts: &[Counts]) -> Self {
        let nobody_said: BTreeSet<String> = counts.iter().flat_map(|c| &c.nobody_said).cloned().collect();
        Self { charged: counts.iter().flat_map(|c| &c.needs_person).filter(|c| !nobody_said.contains(*c)).cloned().collect(), nobody_said }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.charged.is_empty() && self.nobody_said.is_empty()
    }

    /// All of them, one after the other by name.
    pub(super) fn names(&self) -> BTreeSet<&str> {
        self.charged.union(&self.nobody_said).map(String::as_str).collect()
    }

    pub(super) fn count(mut self, counts: &mut Counts) {
        counts.needs_person.append(&mut self.charged);
        counts.needs_person.extend(self.nobody_said.iter().cloned());
        counts.nobody_said.append(&mut self.nobody_said);
    }

    pub(crate) fn why(&self) -> String {
        let names = |clubs: &BTreeSet<String>| clubs.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
        let mut said = Vec::new();
        if !self.charged.is_empty() {
            said.push(format!("This changes what members pay at {}, where Harbor charges. A person has to look at it and load it.", names(&self.charged)));
        }
        if !self.nobody_said.is_empty() {
            said.push(format!(
                "Nobody has said yet who charges the members at {}. Look at this and load it yourself the first time.",
                names(&self.nobody_said)
            ));
        }
        said.join(" ")
    }
}

/// The refusal, which names the clubs.
pub(super) fn needs_person(clubs: &Clubs) -> Error {
    Error::because(403, KIND, clubs.why())
}

pub(super) fn is_for_a_person(e: &Error) -> bool {
    matches!(e, Error::Told(p) if p.kind == KIND)
}

/// Who sent it, or who loads it, is a program and no person.
pub(super) fn is_program(actor: &Value) -> bool {
    actor["kind"] == "key" || actor["kind"] == "system"
}

/// A sum over what is loaded, so that what somebody allowed is what comes in.
pub(super) fn sum(folder: &Folder, recipe: Option<&Value>) -> String {
    let mut sum = Sha256::new();
    let mut add = |bytes: &[u8]| {
        sum.update((bytes.len() as u64).to_be_bytes());
        sum.update(bytes);
    };
    for (name, bytes) in folder {
        add(name.as_bytes());
        add(bytes);
    }
    add(recipe.map(Value::to_string).unwrap_or_default().as_bytes());
    hex::encode(sum.finalize())
}

/// The clubs Harbor may charge where these rows would change what somebody pays. A club nobody decided about, and
/// one that is not in Harbor yet, count as Harbor's. With each row what it is in Harbor, when it is known.
pub(super) async fn clubs(db: &mut PgConnection, listed: &Listed, links: &Links, file: &str, rows: &[(&Row, Option<Uuid>)]) -> Result<Clubs> {
    if !matters(file) || rows.is_empty() {
        return Ok(Clubs::default());
    }
    let mut unknown: BTreeSet<String> = BTreeSet::new();
    let mut named: HashSet<(Uuid, Option<Uuid>)> = HashSet::new();
    let mut memberships: Vec<Uuid> = Vec::new();
    for (row, _) in rows.iter().filter(|_| file != "plans") {
        let own = row.text("club_id").map(|club| (club, row.text("payer_person_id").or(row.text("person_id"))));
        let of = row.text("membership_id").map(|m| listed.stands_for(m).unwrap_or(m));
        memberships.extend(of.and_then(|m| links.find("memberships", m)));
        // One that comes in the same files says its club and payer there.
        for (club, payer) in own.into_iter().chain(of.and_then(|m| listed.place(m))) {
            match links.find("clubs", club) {
                Some(id) => {
                    named.insert((id, payer.and_then(|p| links.find("people", p))));
                }
                None => {
                    unknown.insert(listed.name("clubs", club));
                }
            }
        }
    }
    let there: Vec<Uuid> = rows.iter().filter_map(|r| r.1).collect();
    // What is in Harbor already counts where it is now, too.
    let now = match file {
        "plans" => "SELECT m.club_id, m.account_id FROM memberships.membership m WHERE m.plan_id = ANY($3) AND m.state <> 'ended'".to_string(),
        "memberships" => "SELECT m.club_id, m.account_id FROM memberships.membership m WHERE m.id = ANY($3)".to_string(),
        "payment_methods" | "balances" => format!("SELECT NULL::uuid, t.account_id FROM {} t WHERE t.id = ANY($3)", table(file)),
        _ => format!(
            "SELECT m.club_id, m.account_id FROM memberships.membership m WHERE m.id = ANY($2) OR m.id IN (SELECT t.membership_id FROM {} t WHERE t.id = ANY($3))",
            of_membership(file)
        ),
    };
    let sql = format!(
        "SELECT c.name, NOT billing.charged_here(c.id) AND NOT EXISTS (SELECT 1 FROM platform.run_by r WHERE r.club_id = c.id AND r.area = 'payments')
         FROM platform.club c WHERE c.id IN (SELECT x.club FROM (
           SELECT club, payer FROM jsonb_to_recordset($1) r(club uuid, payer uuid)
           UNION SELECT coalesce(n.club_id, a.club_id), a.person_id FROM ({now}) n(club_id, account_id) JOIN billing.account a ON a.id = n.account_id
         ) x WHERE $2::uuid[] IS NOT NULL AND platform.billed_by_harbor(x.club, x.payer))"
    );
    let told: Vec<Value> = named.iter().map(|(club, payer)| json!({ "club": club, "payer": payer })).collect();
    let found: Vec<(String, bool)> = sqlx::query_as(fixed(sql)).bind(json!(told)).bind(&memberships).bind(&there).fetch_all(db).await?;
    let mut out = Clubs { charged: BTreeSet::new(), nobody_said: unknown };
    for (name, open) in found {
        let clubs = if open { &mut out.nobody_said } else { &mut out.charged };
        clubs.insert(name);
    }
    Ok(out)
}

/// The same for what a complete delivery no longer has: prices for a time and freezes then stop counting.
pub(super) async fn gone(db: &mut PgConnection, checked: &Checked, file: &str) -> Result<Clubs> {
    if !["freezes", "price_changes", "membership_payers"].contains(&file) {
        return Ok(Clubs::default());
    }
    let Some(rows) = checked.files.iter().find(|f| f.spec.name == file).map(|f| &f.rows).filter(|r| !r.is_empty()) else { return Ok(Clubs::default()) };
    let refused = checked.problems.iter().filter(|p| p.file == file).filter_map(|p| p.old_id.as_deref());
    let keys: Vec<&str> = rows.iter().map(|r| r.id.as_str()).chain(refused).collect();
    let sql = format!(
        "SELECT DISTINCT c.name FROM platform.import_record r JOIN {} t ON t.id = r.target_id JOIN memberships.membership m ON m.id = t.membership_id
         JOIN billing.account a ON a.id = m.account_id JOIN platform.club c ON c.id = m.club_id
         WHERE r.source = $1 AND r.file = $2 AND NOT EXISTS (SELECT 1 FROM unnest($3::text[]) k WHERE k = r.source_key) AND platform.billed_by_harbor(m.club_id, a.person_id)
           AND platform.runner(m.club_id, 'memberships', a.person_id) IS DISTINCT FROM 'here' AND NOT EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = m.id){}",
        of_membership(file),
        // A load leaves the parts alone where Harbor runs the payments, and a freeze that is over.
        match file {
            "membership_payers" => " AND platform.runner(m.club_id, 'payments', a.person_id) IS DISTINCT FROM 'here'",
            "freezes" => " AND (t.ends_on IS NULL OR t.ends_on >= platform.today(m.club_id))",
            _ => "",
        }
    );
    let found: Vec<String> = sqlx::query_scalar(fixed(sql)).bind(&checked.source).bind(file).bind(keys).fetch_all(db).await?;
    Ok(Clubs { charged: found.into_iter().collect(), nobody_said: BTreeSet::new() })
}
