//! Who could take a class over: the coaches who are free and qualified, the best of them first, each with the reasons.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// How long somebody needs from a class at one club to a class at another.
const ON_THE_WAY: Duration = Duration::hours(1);

type Moment = DateTime<Utc>;

/// A class that needs a coach.
#[derive(Debug, Clone)]
pub struct Class {
    pub id: Uuid,
    pub club: Uuid,
    pub activity: Uuid,
    /// The qualification it takes, and the level.
    pub needs: Option<(Uuid, i32)>,
    pub starts: Moment,
    pub ends: Moment,
    /// Its day on the club's calendar, and when that day begins and ends.
    pub date: NaiveDate,
    pub day: (Moment, Moment),
    /// Monday is 1 and Sunday is 7.
    pub weekday: i32,
    /// Its start on the club's clock, in minutes after midnight.
    pub from_minute: i32,
    /// Its end, counted from the same midnight.
    pub to_minute: i32,
    /// Those who cannot take it, such as the one who is away.
    pub not: Vec<Uuid>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Held {
    pub kind: Uuid,
    pub level: i32,
    /// Empty when it counts at every club.
    pub club: Option<Uuid>,
    pub until: Option<NaiveDate>,
}

/// Hours in a week, in minutes after midnight.
#[derive(Debug, Clone, Deserialize)]
pub struct Hours {
    pub club: Uuid,
    pub weekday: i32,
    pub from: i32,
    pub to: i32,
}

/// Time that is filled: a class, or time away when no club is named.
#[derive(Debug, Clone)]
pub struct Filled {
    pub from: Moment,
    pub to: Moment,
    pub club: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct Coach {
    pub id: Uuid,
    pub name: String,
    /// The first is named when none of them is the club of the class.
    pub clubs: Vec<(Uuid, String)>,
    pub holds: Vec<Held>,
    pub hours: Vec<Hours>,
    pub filled: Vec<Filled>,
    pub signs_in: bool,
}

/// Why a coach is suggested, or what speaks against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = WhyThisCoach)]
pub enum Why {
    /// Works at the club of the class.
    Here,
    /// Taught this activity at this club in the last 8 weeks.
    TaughtBefore,
    /// Teaches something else at this club that day.
    ThereThatDay,
    /// It is within the hours set for them at this club.
    WithinHours,
    /// Hours are set for them at this club, and it is outside of them.
    OutsideHours,
    /// Teaches at most one other class that day.
    FewClasses,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = SuggestedCoach)]
pub struct Suggested {
    pub id: Uuid,
    pub name: String,
    /// The club of the class when they work there, or else the first of theirs.
    pub club_id: Uuid,
    pub club: String,
    pub why: Vec<Why>,
    /// How often they taught this activity at this club in the last 8 weeks.
    pub taught: i64,
    pub classes_that_day: i32,
    /// Whether they can sign in to Harbor. Without that no message reaches them.
    pub signs_in: bool,
}

/// The best few for one class, and how many more would do.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub coaches: Vec<Suggested>,
    pub more: usize,
}

/// How often each coach taught an activity at a club.
pub type Taught = HashMap<(Uuid, Uuid, Uuid), i64>;

fn qualified(coach: &Coach, class: &Class) -> bool {
    class.needs.is_none_or(|(kind, level)| {
        coach
            .holds
            .iter()
            .any(|h| h.kind == kind && h.level >= level && h.club.is_none_or(|c| c == class.club) && h.until.is_none_or(|until| until >= class.date))
    })
}

/// What fills the time of one coach, by the day it begins, so that a year of classes is not read again for each of them.
#[derive(Default)]
struct Diary {
    days: HashMap<i64, Vec<Filled>>,
    /// What lasts longer than a day.
    long: Vec<Filled>,
}

fn day_of(moment: Moment) -> i64 {
    moment.timestamp().div_euclid(86_400)
}

impl Diary {
    fn add(&mut self, f: Filled) {
        if f.to - f.from > Duration::days(1) { self.long.push(f) } else { self.days.entry(day_of(f.from)).or_default().push(f) }
    }
    /// Everything that could touch this time, or the way to it.
    fn near(&self, from: Moment, to: Moment) -> impl Iterator<Item = &Filled> {
        let days = day_of(from - ON_THE_WAY) - 1..=day_of(to + ON_THE_WAY);
        self.long.iter().chain(days.filter_map(|d| self.days.get(&d)).flatten())
    }
}

fn free(diary: &Diary, class: &Class) -> bool {
    diary.near(class.starts, class.ends).all(|f| {
        let way = if f.club.is_some_and(|c| c != class.club) { ON_THE_WAY } else { Duration::zero() };
        f.to + way <= class.starts || f.from - way >= class.ends
    })
}

/// The best for each class, in the order the classes were given. Whoever comes first for one class counts as teaching it when
/// the next is looked at, so nobody is put first for two classes at the same time.
pub fn suggest(classes: &[Class], coaches: &[Coach], taught: &Taught, best: usize) -> Vec<Found> {
    let mut filled: Vec<Diary> = coaches
        .iter()
        .map(|c| {
            let mut diary = Diary::default();
            c.filled.iter().for_each(|f| diary.add(f.clone()));
            diary
        })
        .collect();
    let mut out = Vec::with_capacity(classes.len());
    for class in classes {
        let not: HashSet<Uuid> = class.not.iter().copied().collect();
        let mut could = Vec::new();
        for (n, coach) in coaches.iter().enumerate() {
            if not.contains(&coach.id) || !qualified(coach, class) || !free(&filled[n], class) {
                continue;
            }
            let that_day: Vec<&Filled> =
                filled[n].near(class.day.0, class.day.1).filter(|f| f.club.is_some() && f.from < class.day.1 && f.to > class.day.0).collect();
            let minutes: i64 = that_day.iter().map(|f| (f.to - f.from).num_minutes()).sum();
            let Some((club_id, club)) = coach.clubs.iter().find(|c| c.0 == class.club).or(coach.clubs.first()).cloned() else { continue };
            let here = club_id == class.club;
            let there = that_day.iter().any(|f| f.club == Some(class.club));
            let times = taught.get(&(coach.id, class.activity, class.club)).copied().unwrap_or(0);
            let mut hours = coach.hours.iter().filter(|h| h.club == class.club).peekable();
            let within = hours.peek().is_some().then(|| hours.any(|h| h.weekday == class.weekday && h.from <= class.from_minute && h.to >= class.to_minute));
            let why = [
                (here, Why::Here),
                (times > 0, Why::TaughtBefore),
                (there, Why::ThereThatDay),
                (within == Some(true), Why::WithinHours),
                (within == Some(false), Why::OutsideHours),
                (that_day.len() < 2, Why::FewClasses),
            ];
            let why = why.into_iter().filter(|w| w.0).map(|w| w.1).collect();
            let place = (within == Some(false), !here, std::cmp::Reverse(times), !there, minutes, coach.name.to_lowercase(), coach.id);
            let classes_that_day = that_day.len() as i32;
            let suggested = Suggested { id: coach.id, name: coach.name.clone(), club_id, club, why, taught: times, classes_that_day, signs_in: coach.signs_in };
            could.push((place, n, suggested));
        }
        could.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, n, _)) = could.first() {
            filled[*n].add(Filled { from: class.starts, to: class.ends, club: Some(class.club) });
        }
        let more = could.len().saturating_sub(best);
        out.push(Found { coaches: could.into_iter().take(best).map(|c| c.2).collect(), more });
    }
    out
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use proptest::prelude::*;

    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }
    fn at(hour: i64) -> Moment {
        Utc.with_ymd_and_hms(2030, 1, 7, 0, 0, 0).unwrap() + Duration::hours(hour)
    }
    /// A class of an hour at club 1 on a Monday.
    fn class(n: u128, hour: i64) -> Class {
        Class {
            id: id(n),
            club: id(1),
            activity: id(50),
            needs: Some((id(60), 2)),
            starts: at(hour),
            ends: at(hour + 1),
            date: at(0).date_naive(),
            day: (at(0), at(24)),
            weekday: 1,
            from_minute: hour as i32 * 60,
            to_minute: (hour as i32 + 1) * 60,
            not: vec![],
        }
    }
    fn coach(n: u128, name: &str, club: u128) -> Coach {
        Coach {
            id: id(n),
            name: name.into(),
            clubs: vec![(id(club), format!("Club {club}"))],
            holds: vec![Held { kind: id(60), level: 2, club: None, until: None }],
            hours: vec![],
            filled: vec![],
            signs_in: false,
        }
    }
    fn names(classes: &[Class], coaches: &[Coach], taught: &Taught) -> Vec<Vec<String>> {
        suggest(classes, coaches, taught, 3).into_iter().map(|f| f.coaches.into_iter().map(|c| c.name).collect()).collect()
    }

    #[test]
    fn the_same_club_comes_first_and_then_who_knows_the_class() {
        let coaches = [coach(10, "Ada", 2), coach(11, "Bo", 1), coach(12, "Cy", 1)];
        let taught = Taught::from([((id(12), id(50), id(1)), 11), ((id(10), id(50), id(1)), 30)]);
        assert_eq!(names(&[class(100, 9)], &coaches, &taught), [["Cy", "Bo", "Ada"]]);
        let found = &suggest(&[class(100, 9)], &coaches, &taught, 1)[0];
        assert_eq!((found.coaches[0].taught, found.more), (11, 2));
        assert_eq!(found.coaches[0].why, [Why::Here, Why::TaughtBefore, Why::FewClasses]);
    }

    #[test]
    fn a_qualification_has_to_reach_the_level_the_club_and_the_day() {
        let mut coaches = ["Low", "Elsewhere", "Ended", "Fits"].map(|n| coach(10 + n.len() as u128, n, 1));
        coaches[0].holds[0].level = 1;
        coaches[1].holds[0].club = Some(id(2));
        coaches[2].holds[0].until = Some(at(-24).date_naive());
        coaches[3].holds[0].until = Some(at(0).date_naive());
        assert_eq!(names(&[class(100, 9)], &coaches, &Taught::new()), [["Fits"]]);
    }

    #[test]
    fn another_club_takes_an_hour_to_get_there_and_time_away_does_not() {
        let mut coaches = [coach(10, "Ada", 1), coach(11, "Bo", 1), coach(12, "Cy", 1)];
        coaches[0].filled.push(Filled { from: at(7), to: at(8) + Duration::minutes(1), club: Some(id(2)) });
        coaches[1].filled.push(Filled { from: at(7), to: at(8), club: Some(id(2)) });
        coaches[2].filled.push(Filled { from: at(0), to: at(9), club: None });
        assert_eq!(names(&[class(100, 9)], &coaches, &Taught::new()), [["Cy", "Bo"]]);
    }

    #[test]
    fn nobody_is_put_first_twice_at_the_same_time() {
        let coaches = [coach(10, "Ada", 1), coach(11, "Bo", 1)];
        assert_eq!(names(&[class(100, 9), class(101, 9), class(102, 9)], &coaches, &Taught::new()), [vec!["Ada", "Bo"], vec!["Bo"], vec![]]);
    }

    #[test]
    fn whoever_is_outside_the_hours_set_comes_last() {
        let mut coaches = [coach(10, "Ada", 1), coach(11, "Bo", 2)];
        coaches[0].hours.push(Hours { club: id(1), weekday: 1, from: 540, to: 599 });
        assert_eq!(names(&[class(100, 9)], &coaches, &Taught::new()), [["Bo", "Ada"]]);
        coaches[0].hours[0].to = 600;
        assert_eq!(names(&[class(100, 9)], &coaches, &Taught::new()), [["Ada", "Bo"]]);
    }

    proptest! {
        /// Taking the first of each never puts anybody in two places at once.
        #[test]
        fn the_first_of_each_can_all_be_taken(hours in prop::collection::vec(0i64..12, 1..25), busy in prop::collection::vec((0usize..6, 0i64..12, 1u128..3), 0..12)) {
            let mut coaches: Vec<Coach> = (0..6).map(|n| coach(10 + n, &format!("Coach {n}"), 1 + n % 2)).collect();
            for (who, hour, club) in busy {
                coaches[who].filled.push(Filled { from: at(hour), to: at(hour + 1), club: Some(id(club)) });
            }
            let classes: Vec<Class> = hours.iter().enumerate().map(|(n, h)| class(100 + n as u128, *h)).collect();
            let mut taken: HashMap<Uuid, Vec<(Moment, Moment)>> = coaches.iter().map(|c| (c.id, c.filled.iter().map(|f| (f.from, f.to)).collect())).collect();
            for (class, found) in classes.iter().zip(suggest(&classes, &coaches, &Taught::new(), 3)) {
                if let Some(first) = found.coaches.first() {
                    let times = taken.get_mut(&first.id).unwrap();
                    prop_assert!(times.iter().all(|t| t.1 <= class.starts || t.0 >= class.ends));
                    times.push((class.starts, class.ends));
                }
            }
        }

        /// The diary leaves out nothing that is in the way, however long it is and whichever day it begins.
        #[test]
        fn a_diary_finds_all_that_is_in_the_way(filled in prop::collection::vec((-9000i64..9000, 1i64..6000, 0u128..3), 0..20), starts in 0i64..24) {
            let minute = |n| at(0) + Duration::minutes(n);
            let all: Vec<Filled> = filled.iter().map(|(from, long, club)| Filled { from: minute(*from), to: minute(from + long), club: (*club > 0).then(|| id(*club)) }).collect();
            let mut diary = Diary::default();
            all.iter().for_each(|f| diary.add(f.clone()));
            let class = class(100, starts);
            let way = |f: &Filled| if f.club.is_some_and(|c| c != class.club) { ON_THE_WAY } else { Duration::zero() };
            prop_assert_eq!(free(&diary, &class), all.iter().all(|f| f.to + way(f) <= class.starts || f.from - way(f) >= class.ends));
            let that_day = |f: &&Filled| f.from < class.day.1 && f.to > class.day.0;
            prop_assert_eq!(diary.near(class.day.0, class.day.1).filter(that_day).count(), all.iter().filter(that_day).count());
        }
    }
}
