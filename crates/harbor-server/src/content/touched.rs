//! Who a rule for freezes or leaving is for, counted before it is published.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use harbor_core::content;
use sqlx::PgConnection;
use uuid::Uuid;

use super::read::as_version;
use super::{Stored, sees};
use crate::auth::Caller;
use crate::catalog::{self, Shelf, Version};
use crate::error::Result;

pub(super) const RULES: [&str; 3] = ["freeze_policy", "cancel_policy", "plan_change"];

/// 12400 as 12,400.
fn grouped(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, c) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn memberships(n: i64) -> String {
    if n == 1 { "1 membership".into() } else { format!("{} memberships", grouped(n)) }
}

/// What it costs whoever it is for. Compared only where both are asked for in the same way.
fn dearer(old: &Version, new: &Version) -> bool {
    let fee = |v: &Version| v.money("monthly_fee").map_or(0, |m| m.0);
    match new.kind.as_str() {
        "plan_change" => false,
        "cancel_policy" => {
            let how = |v: &Version| v.text("early_is").unwrap_or("part").to_string();
            how(old) == how(new)
                && match how(new).as_str() {
                    "months" => new.number("early_months") > old.number("early_months"),
                    "amount" => new.money("early_amount") > old.money("early_amount"),
                    _ => new.number("early_percent").unwrap_or(100) > old.number("early_percent").unwrap_or(100),
                }
        }
        _ => old.yes("fee_once") == new.yes("fee_once") && fee(new) > fee(old),
    }
}

/// One sentence for each thing that publishing these rules changes, over the clubs the caller may see.
pub(super) async fn said(db: &mut PgConnection, caller: &Caller, set: &[Stored], on: NaiveDate) -> Result<Vec<String>> {
    let rules: Vec<&Stored> = set.iter().filter(|d| RULES.contains(&d.kind.as_str())).collect();
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    let there: Vec<(Uuid, Uuid, i64)> = sqlx::query_as(
        "SELECT club_id, plan_id, count(*) FROM memberships.membership WHERE state IN ('active', 'frozen', 'pending') AND ($1::uuid[] IS NULL OR club_id = ANY($1)) GROUP BY 1, 2",
    )
    .bind(sees(caller))
    .fetch_all(&mut *db)
    .await?;
    let before = catalog::in_effect(db, &RULES, None, on).await?;
    let mut after: Vec<Version> = before.iter().filter(|v| !rules.iter().any(|d| d.item_id == v.item_id)).cloned().collect();
    after.extend(rules.iter().filter(|d| !d.retires).map(|d| as_version(d, on)));

    let mut out = Vec::new();
    for d in rules {
        let many = set.len() > 1;
        let mut say = |text: String| out.push(if many { format!("{}: {text}", d.title) } else { text });
        let kinds = content::ids(&d.body, "freeze_kind");
        let rule = |shelf: &Shelf, plan: Uuid| -> Option<Version> {
            match d.kind.as_str() {
                "cancel_policy" => shelf.leaving(plan).cloned(),
                "plan_change" => shelf.changing(plan, None).cloned(),
                _ => shelf.freeze(*kinds.first()?, plan).cloned(),
            }
        };
        let (mut won, mut clubs, mut left, mut keep) = (0, BTreeSet::new(), 0, 0);
        let mut others: BTreeMap<String, i64> = BTreeMap::new();
        let mut places: (Vec<Uuid>, Vec<Uuid>) = Default::default();
        for (club, plan, n) in &there {
            let was = rule(&Shelf::from(&before, *club, on), *plan);
            let is = rule(&Shelf::from(&after, *club, on), *plan);
            let mine = is.as_ref().is_some_and(|v| v.item_id == d.item_id);
            if mine {
                won += n;
                clubs.insert(*club);
                places.0.push(*club);
                places.1.push(*plan);
                if was.zip(is).is_some_and(|(was, is)| dearer(&was, &is)) {
                    keep += n;
                }
                continue;
            }
            if d.retires && was.is_some_and(|v| v.item_id == d.item_id) && is.is_none() {
                left += n;
            }
            let named = as_version(d, on);
            let (at, plans) = (named.clubs.clone(), named.ids("products"));
            if !d.retires && (at.is_empty() || at.contains(club)) && (plans.is_empty() || plans.contains(plan)) {
                *others.entry(is.map_or(String::new(), |v| v.title)).or_default() += n;
            }
        }
        if d.retires {
            if left > 0 {
                let what = match d.kind.as_str() {
                    "cancel_policy" => "has no rule for leaving after this. Leaving early then costs all that is left of the shortest stay.",
                    "plan_change" => "can change plan on any day after this.",
                    _ => "cannot be frozen in this way any more.",
                };
                let what = if left == 1 { what.to_string() } else { what.replacen("has ", "have ", 1) };
                say(format!("{} {what}", memberships(left)));
            }
            continue;
        }
        let at = if clubs.len() == 1 { "1 club".into() } else { format!("{} clubs", clubs.len()) };
        say(if won == 0 { "It applies to nobody now.".into() } else { format!("It applies to {} at {at}.", memberships(won)) });
        for (title, n) in others.into_iter().filter(|o| !o.0.is_empty()) {
            say(format!("{} {} by {title}, which is more exact or newer.", memberships(n), if n == 1 { "goes" } else { "go" }));
        }
        if keep > 0 {
            say(format!("It costs more than before. {} signed for less and {} that.", memberships(keep), if keep == 1 { "keeps" } else { "keep" }));
        }
        if let Some(most) = d.body.get("max_days").and_then(serde_json::Value::as_i64) {
            let longer: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
                   JOIN unnest($1::uuid[], $2::uuid[]) p (club_id, plan_id) ON p.club_id = m.club_id AND p.plan_id = m.plan_id JOIN memberships.freeze_kind k ON k.code = c.details ->> 'code'
                 WHERE c.kind = 'freeze' AND k.item_id = ANY($3) AND (c.state = 'scheduled' OR c.state = 'done' AND m.state = 'frozen')
                   AND ((c.details ->> 'until') IS NULL OR (c.details ->> 'until')::date >= $4 AND (c.details ->> 'until')::date - c.effective_on + 1 > $5)",
            )
            .bind(places.0)
            .bind(places.1)
            .bind(&kinds)
            .bind(on)
            .bind(most as i32)
            .fetch_one(&mut *db)
            .await?;
            if longer > 0 {
                say(if longer == 1 {
                    "1 freeze is longer than this and stays as it is.".into()
                } else {
                    format!("{} freezes are longer than this and stay as they are.", grouped(longer))
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_large_number_is_read_in_threes() {
        assert_eq!([7, 412, 12_400, 1_000_000].map(super::grouped), ["7", "412", "12,400", "1,000,000"]);
    }
}
