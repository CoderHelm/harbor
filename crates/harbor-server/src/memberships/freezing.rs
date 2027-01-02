//! Whether a rule allows a freeze, and what it allows instead. The dialog shows what these say, and saving asks them again.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{Datelike, Duration, Months, NaiveDate, Utc};
use harbor_core::membership::{Life, What};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::changes::days;
use super::effect::Says;
use super::rules::{FreezeTerms, Rules};
use super::store::{self, Record};
use super::words::amount;
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

/// What the rules look at, besides the days that are asked for.
pub struct Standing<'a> {
    pub life: &'a Life,
    pub today: NaiveDate,
    /// The kinds whose days count toward the most in a year.
    pub counted: Vec<String>,
    /// What the payer owes that is late.
    pub owes_minor: i64,
    /// Whether somebody said they leave.
    pub leaving: bool,
    pub currency: String,
}

pub async fn standing<'a>(db: &mut PgConnection, r: &Record, life: &'a Life, counted: Vec<String>) -> Result<Standing<'a>> {
    let term = life.term_on(r.today);
    let owes_minor = sqlx::query_scalar("SELECT billing.overdue($1, $2)").bind(term.account_id).bind(r.today).fetch_one(db).await?;
    let leaving = r.changes.iter().any(|c| c.state == "scheduled" && matches!(c.details.0, What::Cancel { .. } | What::BuyOut { .. }));
    Ok(Standing { life, today: r.today, counted, owes_minor, leaving: leaving && life.ends_on.is_some(), currency: term.currency.clone() })
}

type Range = (NaiveDate, Option<NaiveDate>);

fn year_from(day: NaiveDate) -> NaiveDate {
    day + Months::new(12)
}

impl Standing<'_> {
    /// The most days and the most freezes that fall in one year, among the years this one is in.
    fn in_a_year(&self, f: &FreezeTerms, on: NaiveDate, until: NaiveDate) -> (i64, i64) {
        let others = self.life.freezes.iter().filter(|f| f.code.as_ref().is_none_or(|c| self.counted.contains(c))).map(|f| (f.from, f.to));
        let all: Vec<Range> = others.chain([(on, Some(until))]).collect();
        let years: Vec<NaiveDate> = if f.own_year {
            let mut day = self.life.starts_on;
            let mut out = Vec::new();
            for n in 1.. {
                if day > until {
                    break;
                }
                if year_from(day) > on {
                    out.push(day);
                }
                day = self.life.starts_on + Months::new(12 * n);
            }
            out
        } else {
            all.iter().map(|r| r.0).filter(|from| *from <= until && year_from(*from) > on).collect()
        };
        let mut most = (0, 0);
        for year in years {
            let last = year_from(year) - Duration::days(1);
            let inside = |r: &Range| (r.1.unwrap_or(last).min(last) - r.0.max(year)).num_days() + 1;
            most.0 = most.0.max(all.iter().map(inside).filter(|d| *d > 0).sum());
            most.1 = most.1.max(all.iter().filter(|r| r.0 >= year && r.0 <= last).count() as i64);
        }
        most
    }

    /// Why no freeze of this kind can begin at all today.
    pub fn never(&self, f: &FreezeTerms) -> Option<String> {
        if f.not_while_owing && self.owes_minor > 0 {
            return Some(format!("{} is owed and late.", amount(self.owes_minor, &self.currency)));
        }
        (f.not_after_notice && self.leaving).then(|| "They are leaving, so it cannot be frozen any more.".into())
    }

    /// The first day the rule lets one begin.
    pub fn first_day(&self, f: &FreezeTerms) -> NaiveDate {
        let asked = if f.notice_days > 0 { self.today + Duration::days(f.notice_days) } else { self.today - Duration::days(f.back_days) };
        let mut day = asked.max(self.life.starts_on + Duration::days(f.not_first_days));
        if f.begins_with_month && day.day() != 1 {
            day = first_of_next(day);
        }
        // Not in the middle of another one.
        while let Some(other) = self.life.freeze_on(day) {
            let Some(to) = other.to else { break };
            day = to + Duration::days(1);
            if f.begins_with_month && day.day() != 1 {
                day = first_of_next(day);
            }
        }
        day
    }

    /// The last day of the longest one from a day on. None when nothing limits it.
    pub fn longest(&self, f: &FreezeTerms, on: NaiveDate) -> Option<NaiveDate> {
        let next = self.life.freezes.iter().map(|o| o.from).filter(|from| *from > on).min().map(|from| from - Duration::days(1));
        let most = f.max_days.map(|n| on + Duration::days(n - 1));
        let mut last = [next, most, self.life.ends_on].into_iter().flatten().min();
        if let Some(limit) = f.days_a_year {
            let mut day = on + Duration::days(limit - 1);
            day = last.map_or(day, |l| l.min(day));
            while day >= on && self.in_a_year(f, on, day).0 > limit {
                day -= Duration::days(1);
            }
            last = Some(day);
        }
        last
    }

    /// How many days it goes over what the rule allows, by the part that is furthest over.
    pub fn over(&self, f: &FreezeTerms, on: NaiveDate, until: Option<NaiveDate>) -> i64 {
        let soon = |first: NaiveDate| (first - on).num_days();
        let mut over = vec![0, soon(self.life.starts_on + Duration::days(f.not_first_days))];
        if f.notice_days > 0 {
            over.push(soon(self.today + Duration::days(f.notice_days)));
        }
        // Without an end it is over by a whole year at least.
        let long = until.map_or(366, |u| (u - on).num_days() + 1);
        over.extend(f.max_days.map(|most| long - most));
        over.extend(f.days_a_year.map(|most| self.in_a_year(f, on, until.unwrap_or(year_from(on))).0 - most));
        over.into_iter().max().unwrap_or(0)
    }

    /// What the rule says about one that begins and ends on these days.
    pub fn says(&self, f: &FreezeTerms, on: NaiveDate, until: Option<NaiveDate>) -> Vec<Says> {
        let mut out = Vec::new();
        let mut say = |ok: bool, text: String| out.push(Says { ok, text });
        if let Some(no) = self.never(f) {
            say(false, no);
        }
        let open = self.life.starts_on + Duration::days(f.not_first_days);
        if on < open {
            say(false, format!("Not in the first {} of a membership, so not before {open}.", days(f.not_first_days)));
        }
        let asked = self.today + Duration::days(f.notice_days);
        if f.notice_days > 0 && on < asked {
            say(false, format!("It is asked for {} ahead, so not before {asked}.", days(f.notice_days)));
        }
        if f.begins_with_month && on.day() != 1 {
            say(false, "It begins on the first day of a month.".into());
        }
        let long = until.map(|u| (u - on).num_days() + 1);
        if f.min_days.is_some_and(|least| long.is_some_and(|n| n < least)) {
            say(false, format!("The shortest is {}.", days(f.min_days.unwrap_or(1))));
        }
        if let Some(most) = f.max_days
            && long.is_none_or(|n| n > most)
        {
            say(
                false,
                match long {
                    None => format!("The longest at a time is {}, so give it a last day.", days(most)),
                    Some(_) => format!("The longest at a time is {}.", days(most)),
                },
            );
        }
        let year = if f.own_year { "a membership year" } else { "twelve months" };
        let (used, times) = self.in_a_year(f, on, until.unwrap_or(year_from(on)));
        if let Some(most) = f.days_a_year {
            match until {
                None => say(false, format!("The rule allows {} in {year}, so give it a last day.", days(most))),
                Some(_) if used > most => say(false, format!("The rule allows {} in {year}, and this makes {used}.", days(most))),
                Some(_) => say(true, format!("{} of the {} allowed in {year}.", days(used), days(most))),
            }
        }
        if let Some(most) = f.times_a_year {
            let allowed = if most == 1 { "one freeze".into() } else { format!("{most} freezes") };
            if times > most {
                say(false, format!("The rule allows {allowed} in {year}, and this is number {times}."));
            } else {
                say(true, format!("Freeze {times} of the {most} allowed in {year}."));
            }
        }
        out
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct From {
    /// The first day of the freeze that is thought of. Leave out for the first one that is allowed.
    pub on: Option<NaiveDate>,
}

/// One kind of freeze, and what is possible with it for this membership.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct FreezeWay {
    #[serde(flatten)]
    pub terms: FreezeTerms,
    /// Why there can be none of this kind now. Missing when there can.
    pub no: Option<String>,
    /// The first day it may begin.
    pub first_day: NaiveDate,
    /// The day it begins in the days below: the one that was asked for, or `first_day`.
    pub on: NaiveDate,
    /// The last day of the shortest one that begins on that day.
    pub shortest: NaiveDate,
    /// The last day of the longest one. Missing when nothing limits it.
    pub longest: Option<NaiveDate>,
    /// How many days of the year's most are left on that day. Missing without a most.
    pub days_left: Option<i64>,
    /// How many freezes of the year's most are left.
    pub times_left: Option<i64>,
}

/// The kinds of freeze there are for a membership, with the days that are allowed, what is left in the year and the cost.
#[utoipa::path(get, path = "/v1/memberships/{id}/freezes", operation_id = "listFreezeWays", tag = "Memberships", params(("id" = Uuid, Path), From),
    responses((status = 200, body = Vec<FreezeWay>), (status = 404, body = Problem)))]
pub async fn ways(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<From>) -> Result<Json<Vec<FreezeWay>>> {
    caller.need_any(&["memberships.read"])?;
    let mut db = app.pool.acquire().await?;
    let records = store::load(&mut db, &[id], Utc::now()).await?;
    let r = records.first().ok_or_else(|| Error::not_found("membership"))?;
    caller.need_of("memberships.read", r.row.club_id, "membership")?;
    let life = r.built()?.life;
    let day = q.on.unwrap_or(r.today).max(r.today).max(life.starts_on);
    let (rules, s) = by_day(&mut db, r, &life, day).await?;
    Ok(Json(rules.freezes().into_iter().map(|f| s.way(f, q.on)).collect()))
}

async fn by_day<'a>(db: &mut PgConnection, r: &Record, life: &'a Life, day: NaiveDate) -> Result<(Rules, Standing<'a>)> {
    let term = life.term_on(day);
    let rules = Rules::of(db, r, term.plan_id, term.club_id, &term.currency, day).await?;
    let counted = rules.codes_that_count().into_iter().map(Into::into).collect();
    let s = standing(db, r, life, counted).await?;
    Ok((rules, s))
}

/// What the rules offer a member who asks without staff, from tomorrow on, in the words a member reads, and what the payer owes that is late.
pub(super) async fn by_themselves(db: &mut PgConnection, r: &Record, life: &Life, on: Option<NaiveDate>) -> Result<(Vec<FreezeWay>, i64)> {
    let (rules, s) = by_day(db, r, life, on.unwrap_or(r.today).max(r.today).max(life.starts_on)).await?;
    let ways = rules.freezes().into_iter().map(|f| {
        let way = s.way(FreezeTerms { notice_days: f.notice_days.max(1), ..f }, on);
        let no = if way.terms.not_while_owing && s.owes_minor > 0 {
            Some(format!("{} is overdue. Pay it first, and then you can freeze.", amount(s.owes_minor, &s.currency)))
        } else if way.terms.not_after_notice && s.leaving {
            Some("You have ended your membership. Keep it first, and then you can freeze.".into())
        } else {
            way.no
        };
        FreezeWay { no, ..way }
    });
    Ok((ways.collect(), s.owes_minor))
}

impl Standing<'_> {
    fn way(&self, f: FreezeTerms, asked: Option<NaiveDate>) -> FreezeWay {
        let first_day = self.first_day(&f);
        let on = asked.unwrap_or(first_day);
        let shortest = on + Duration::days(f.min_days.unwrap_or(1) - 1);
        let longest = self.longest(&f, on);
        let (used, times) = self.in_a_year(&f, on, on);
        let days_left = f.days_a_year.map(|most| (most - used + 1).max(0));
        let times_left = f.times_a_year.map(|most| (most - times + 1).max(0));
        let no = self.never(&f).or_else(|| {
            let gone = self.life.ends_on.is_some_and(|e| first_day > e) || self.life.freeze_on(first_day).is_some();
            if gone {
                Some("There is no day left on which it could begin.".into())
            } else if times_left == Some(0) {
                Some(match f.times_a_year {
                    Some(n) if n > 1 => format!("All {n} freezes of the year are used."),
                    _ => "The one freeze of the year is used.".into(),
                })
            } else if days_left == Some(0) {
                Some(format!("All {} of the year are used.", days(f.days_a_year.unwrap_or(0))))
            } else if longest.is_some_and(|l| l < shortest) {
                Some(format!("The shortest is {}, and fewer are left.", days(f.min_days.unwrap_or(1))))
            } else {
                None
            }
        });
        FreezeWay { no, first_day, on, shortest, longest, days_left, times_left, terms: f }
    }
}

fn first_of_next(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day) + Months::new(1)
}
