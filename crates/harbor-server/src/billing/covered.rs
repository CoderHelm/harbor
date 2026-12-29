//! What of an overdue bill is for a membership, and what for a class somebody booked. Whoever is covered by the membership of
//! somebody else answers for that alone, and never for what the payer bought for themselves. It is only asked at the door: the
//! books, the bill and what the payer is asked for do not know this split.

use std::collections::HashMap;

use chrono::NaiveDate;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::debts::GRACE;
use crate::error::Result;

/// What is overdue on a bill for one thing.
#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    pub membership: Option<Uuid>,
    /// Who booked the class that a fee is for.
    pub booked_by: Option<Uuid>,
    pub minor: i64,
    /// The part of it for which the days of grace are over too.
    pub late_minor: i64,
    pub due_on: NaiveDate,
}

/// What a bill has for one thing, and what was paid on the whole of it.
#[derive(FromRow)]
struct Part {
    account_id: Uuid,
    invoice_id: Uuid,
    membership: Option<Uuid>,
    booked_by: Option<Uuid>,
    minor: i64,
    paid_minor: i64,
    overdue_minor: i64,
    late_minor: i64,
    due_on: NaiveDate,
    /// Money of the payer that no bill has yet: a payment on its way, and what they have paid ahead.
    loose_minor: i64,
}

/// The overdue bills of these payers. They are the ones `overdue_of` found, so this reads nothing for everybody else.
pub async fn shares_of(db: &mut PgConnection, club: Uuid, accounts: &[Uuid], today: NaiveDate) -> Result<HashMap<Uuid, Vec<Share>>> {
    if accounts.is_empty() {
        return Ok(HashMap::new());
    }
    let parts: Vec<Part> = sqlx::query_as(
        "WITH payer AS MATERIALIZED (
           SELECT a.id, billing.late_since(a.id, $2, coalesce((SELECT greatest(0, grace_days) FROM billing.club_settings WHERE club_id = $4), $3)) AS late_since,
             (SELECT coalesce(sum(amount_minor), 0) FROM billing.payment WHERE account_id = a.id AND state IN ('sent', 'unknown', 'pending'))
             + greatest(0, (SELECT coalesce(sum(open_minor), 0) FROM billing.invoice_standing WHERE account_id = a.id AND open_minor > 0)
               + (SELECT coalesce(sum(open_minor), 0) FROM billing.old_invoice WHERE account_id = a.id AND due_on IS NOT NULL)
               - (SELECT coalesce(sum(amount_minor), 0) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable')) AS loose
           FROM billing.account a WHERE a.id = ANY($1)),
         bill AS MATERIALIZED (
           SELECT p.id AS account_id, p.loose, i.id, i.due_on, i.total_minor - i.open_minor AS paid, billing.late(i.id, $2) AS overdue, billing.late(i.id, p.late_since) AS late
           FROM payer p JOIN billing.invoice_standing i ON i.account_id = p.id AND i.open_minor > 0)
         SELECT b.account_id, b.id AS invoice_id, l.membership_id AS membership, w.booked_by, sum(l.net_minor + l.tax_minor)::bigint AS minor,
             b.paid AS paid_minor, b.overdue AS overdue_minor, b.late AS late_minor, b.due_on, b.loose::bigint AS loose_minor
           FROM bill b JOIN billing.invoice_line l ON l.invoice_id = b.id
           CROSS JOIN LATERAL (SELECT CASE WHEN l.once_key LIKE 'booking:%' THEN l.person_id END AS booked_by) w
           WHERE b.overdue > 0 GROUP BY 1, 2, 3, 4, 6, 7, 8, 9, 10
         UNION ALL SELECT p.id, o.id, o.membership_id, NULL, o.open_minor, 0, o.open_minor, CASE WHEN o.due_on < p.late_since THEN o.open_minor ELSE 0 END, o.due_on, p.loose::bigint
           FROM payer p JOIN billing.old_invoice o ON o.account_id = p.id AND o.open_minor > 0 AND o.due_on < $2",
    )
    .bind(accounts)
    .bind(today)
    .bind(GRACE)
    .bind(club)
    .fetch_all(db)
    .await?;
    let mut of: HashMap<Uuid, Vec<Part>> = HashMap::new();
    for p in parts {
        of.entry(p.account_id).or_default().push(p);
    }
    Ok(of.into_iter().map(|(account, parts)| (account, shared(parts))).collect())
}

/// Money goes to memberships first and to the oldest bill first.
fn shared(mut parts: Vec<Part>) -> Vec<Share> {
    parts.sort_by_key(|p| (p.membership.is_none(), p.due_on, p.invoice_id, p.booked_by.is_none(), p.membership, p.booked_by));
    let (mut on, mut out): (HashMap<Uuid, i64>, Vec<Share>) = (HashMap::new(), Vec::new());
    // What takes something off a bill pays for the rest of it.
    for p in parts.iter().filter(|p| p.minor < 0) {
        *on.entry(p.invoice_id).or_default() += p.minor;
    }
    let loose = parts.first().map_or(0, |p| p.loose_minor);
    let (mut now, mut later) = (loose, loose);
    let less = |from: &mut i64, minor: i64| {
        let taken = minor.min(*from);
        *from -= taken;
        minor - taken
    };
    for p in parts.iter().filter(|p| p.minor > 0) {
        let at = on.entry(p.invoice_id).or_default();
        let (from, to) = (*at, *at + p.minor);
        *at = to;
        // What was paid covers the beginning of a bill, and what is overdue comes right after it.
        let within = |due: i64| (to.min(p.paid_minor + due) - from.max(p.paid_minor)).max(0);
        let (minor, late_minor) = (less(&mut now, within(p.overdue_minor)), less(&mut later, within(p.late_minor)));
        if minor > 0 {
            out.push(Share { membership: p.membership, booked_by: p.booked_by, minor, late_minor: late_minor.min(minor), due_on: p.due_on });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BILL: Uuid = Uuid::from_u128(1);
    const PLAN: Uuid = Uuid::from_u128(2);

    fn part(membership: Option<Uuid>, minor: i64, paid: i64, overdue: i64) -> Part {
        Part {
            account_id: Uuid::nil(),
            invoice_id: BILL,
            membership,
            booked_by: None,
            minor,
            paid_minor: paid,
            overdue_minor: overdue,
            late_minor: overdue,
            due_on: NaiveDate::MIN,
            loose_minor: 0,
        }
    }

    fn for_plan(parts: Vec<Part>) -> i64 {
        shared(parts).iter().filter(|s| s.membership == Some(PLAN)).map(|s| s.minor).sum()
    }

    #[test]
    fn what_was_paid_on_a_mixed_bill_is_for_the_membership_first() {
        let bill = |paid: i64| vec![part(None, 4_000, paid, 14_000 - paid), part(Some(PLAN), 10_000, paid, 14_000 - paid)];
        assert_eq!([0, 4_000, 10_000, 12_000].map(|paid| for_plan(bill(paid))), [10_000, 6_000, 0, 0]);
        let all: i64 = shared(bill(4_000)).iter().map(|s| s.minor).sum();
        assert_eq!(all, 10_000, "nothing that is owed is lost");
    }

    #[test]
    fn a_payment_on_its_way_is_for_the_membership_first_too() {
        let mut bill = vec![part(None, 4_000, 0, 14_000), part(Some(PLAN), 10_000, 0, 14_000)];
        bill.iter_mut().for_each(|p| p.loose_minor = 10_000);
        assert_eq!(for_plan(bill), 0);
    }

    #[test]
    fn of_a_bill_in_parts_only_the_part_that_is_due_counts() {
        // Of 140.00 the first 70.00 is due and 30.00 of it is paid.
        assert_eq!(for_plan(vec![part(Some(PLAN), 10_000, 3_000, 4_000), part(None, 4_000, 3_000, 4_000)]), 4_000);
        assert_eq!(for_plan(vec![part(Some(PLAN), 5_000, 3_000, 4_000), part(None, 9_000, 3_000, 4_000)]), 2_000);
    }

    #[test]
    fn a_line_that_takes_something_off_lowers_the_membership() {
        assert_eq!(for_plan(vec![part(Some(PLAN), 10_000, 0, 8_000), part(None, -2_000, 0, 8_000)]), 8_000);
    }
}
