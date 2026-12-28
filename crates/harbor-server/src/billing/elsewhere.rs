//! Payers whom another system still charges, beside a member whom Harbor bills. Harbor bills nobody for a
//! membership while it may not charge everyone who pays for it.

use std::collections::HashMap;

use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{Error, Result};

/// Why a membership waits for one of its payers.
pub fn still_charged(name: &str) -> String {
    format!("{name} pays for this and is still charged by the current system.")
}

#[derive(Clone, Copy)]
pub enum Payer {
    Account(Uuid),
    /// It may have no account at the club yet.
    Company(Uuid),
}

/// Refuses somebody new who would pay for a membership of a payer (`own`) whom Harbor bills, while the
/// current system charges the new one.
pub async fn refuse(db: &mut PgConnection, club: Uuid, own: Uuid, new: Payer) -> Result<()> {
    // Nobody may change who charges them between this look and the end of the change.
    sqlx::query("SELECT platform.steady()").execute(&mut *db).await?;
    let (account, company) = match new {
        Payer::Account(id) => (Some(id), None),
        Payer::Company(id) => (None, Some(id)),
    };
    let found: Option<(String, bool, String)> = sqlx::query_as(
        "WITH new AS (SELECT person_id, company_id FROM billing.account WHERE id = $3 UNION ALL SELECT NULL, $4::uuid WHERE $4::uuid IS NOT NULL)
         SELECT coalesce(p.first_name || ' ' || p.last_name, c.name, 'This payer'), n.company_id IS NOT NULL, coalesce(op.first_name || ' ' || op.last_name, oc.name, 'the payer until now')
         FROM new n CROSS JOIN billing.account o LEFT JOIN people.person p ON p.id = n.person_id LEFT JOIN people.company c ON c.id = n.company_id
           LEFT JOIN people.person op ON op.id = o.person_id LEFT JOIN people.company oc ON oc.id = o.company_id
         WHERE o.id = $2 AND platform.runner($1, 'payments', o.person_id) = 'here' AND platform.runner($1, 'payments', n.person_id) = 'there'",
    )
    .bind(club)
    .bind(own)
    .bind(account)
    .bind(company)
    .fetch_optional(db)
    .await?;
    let Some((name, is_company, own)) = found else { return Ok(()) };
    let first = if is_company {
        format!("A company comes to Harbor only with the whole club, so do this when the club has moved. Until then {own} pays.")
    } else {
        format!("Bring {name} to Harbor first. Until then {own} pays.")
    };
    Err(Error::conflict(format!("{} {first}", still_charged(&name))))
}

/// Somebody who pays a part of a membership and keeps all of it from being billed.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct OtherPayer {
    /// None for a company.
    pub person_id: Option<Uuid>,
    /// None for a person.
    pub company_id: Option<Uuid>,
    pub name: String,
    /// `other_system` when the current system still charges them, `credit_waits` when credit of theirs did not come in and
    /// nobody has decided about it, or `paid_there` when the current system took a payment that nobody has explained yet, or its files say that days are paid.
    pub reason: String,
}

impl OtherPayer {
    /// What is wrong, and what to do.
    pub fn text(&self) -> String {
        let name = &self.name;
        match (self.reason.as_str(), self.company_id) {
            ("credit_waits", _) => {
                format!("{name} pays a part, and credit of {name} from the switch is still open. Open the last import and say what becomes of it.")
            }
            ("paid_there", _) => {
                format!("{name} pays a part, and the current system took a payment from {name} too or says that days are paid. Say what is right.")
            }
            (_, Some(_)) => {
                format!("{} A company comes to Harbor only with the whole club. Until then end that part.", still_charged(name))
            }
            _ => format!("{} Bring {name} to Harbor, or end that part.", still_charged(name)),
        }
    }
}

/// The first and last day of each bill a membership still waits for.
pub(super) type Waiting = HashMap<Uuid, Vec<(NaiveDate, NaiveDate)>>;

/// Who beside its own payer is in the way of these bills.
pub(super) async fn in_the_way(db: &mut PgConnection, club: Uuid, waiting: &Waiting) -> Result<HashMap<Uuid, Vec<OtherPayer>>> {
    #[derive(FromRow)]
    struct Row {
        membership_id: Uuid,
        person_id: Option<Uuid>,
        company_id: Option<Uuid>,
        name: String,
        company_share: bool,
        starts_on: Option<NaiveDate>,
        ends_on: Option<NaiveDate>,
        charged_there: bool,
        credit_waits: bool,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT * FROM (
           SELECT w.membership_id, w.person_id, w.company_id, w.name, w.company_share, w.starts_on, w.ends_on, NOT platform.harbor_began($1, w.person_id) AS charged_there, platform.credit_waits($1, w.person_id, w.company_id) AS credit_waits,
             w.account_id IS NOT NULL AND billing.paid_there(w.account_id) AS paid_there
           FROM platform.who_pays($1) w WHERE NOT w.own AND w.membership_id = ANY($2)) x
         WHERE charged_there OR credit_waits OR paid_there ORDER BY name, starts_on",
    )
    .bind(club)
    .bind(waiting.keys().copied().collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    let mut out: HashMap<Uuid, Vec<OtherPayer>> = HashMap::new();
    for r in rows {
        let (from, to) = (r.starts_on.unwrap_or(NaiveDate::MIN), r.ends_on.unwrap_or(NaiveDate::MAX));
        // A company pays its share day by day. Any other part counts for the bills that begin on its days.
        let meets = |bill: &(NaiveDate, NaiveDate)| {
            let until = if r.company_share { bill.1 } else { bill.0 };
            from <= until && bill.0 <= to
        };
        if !waiting.get(&r.membership_id).is_some_and(|bills| bills.iter().any(meets)) {
            continue;
        }
        let reason = match (r.charged_there, r.credit_waits) {
            (true, _) => "other_system",
            (_, true) => "credit_waits",
            _ => "paid_there",
        };
        let reason = reason.into();
        let one = OtherPayer { person_id: r.person_id, company_id: r.company_id, name: r.name, reason };
        let all = out.entry(r.membership_id).or_default();
        if !all.contains(&one) {
            all.push(one);
        }
    }
    Ok(out)
}
