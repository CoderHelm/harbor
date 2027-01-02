//! What every number of a report means. A number, the rows behind it and the sentence beside it all come from here,
//! so they cannot say different things.

use serde::Serialize;
use utoipa::ToSchema;

/// One number of the overview.
#[derive(Serialize, ToSchema)]
#[schema(as = ReportNumber)]
pub struct Number {
    pub code: &'static str,
    pub name: &'static str,
    /// What is counted, in one or two sentences to show beside the number.
    pub about: &'static str,
    /// The permission it takes beside `reports.read`, at every club it counts.
    pub needs: &'static str,
    /// What comes with it.
    pub also: &'static [Also],
    #[serde(skip)]
    pub(super) counted: &'static str,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ReportNumberPart)]
pub struct Also {
    pub code: &'static str,
    pub name: &'static str,
}

const fn also(code: &'static str, name: &'static str) -> Also {
    Also { code, name }
}

pub const JOINED: &str = "joined";
pub const CANCELLED: &str = "cancelled";
pub const ATTENDANCE: &str = "attendance";

/// Which sessions are a class, and which of them count, for the clubs $1 and the days $2. The number of a day and the
/// report over many days both begin here.
macro_rules! classes {
    (from) => {
        "bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN bookings.activity_kind k ON k.code = a.kind AND k.books = 'place'"
    };
    (on) => {
        "s.state = 'published'"
    };
    (which) => {
        concat!("s.club_id = ANY($1) AND s.on_date = ANY($2) AND ", classes!(on))
    };
    (not_marked) => {
        "(s.taken > 0 AND s.came + s.missed = 0 AND s.ends_at < now())"
    };
}
pub(super) const CLASSES: &str = classes!(from);
pub(super) const CLASSES_ON: &str = classes!(on);
pub(super) const CLASSES_OF: &str = classes!(which);
pub(super) const NOT_MARKED: &str = classes!(not_marked);

/// Each query takes the clubs as $1 and the days as $2. It answers one row for every thing it counts: what it is about,
/// the club, the day, what it adds to the number, and what it adds to the parts, in their order.
pub static NUMBERS: [Number; 3] = [
    Number {
        code: JOINED,
        name: "Joined",
        about: "Memberships that began on this day, at the club where they began. One that was called off or taken back within the days allowed is not counted.",
        needs: "memberships.read",
        also: &[],
        counted: "SELECT m.id AS about, at.club_id, m.starts_on AS day, 1::bigint AS value, '{}'::bigint[] AS parts
            FROM memberships.membership m
            CROSS JOIN LATERAL (SELECT coalesce((SELECT (c.details ->> 'from_club')::uuid FROM memberships.membership_change c
              WHERE c.membership_id = m.id AND c.kind = 'transfer_club' AND c.state = 'done' AND c.effective_on > m.starts_on ORDER BY c.number LIMIT 1), m.club_id) AS club_id) at
            WHERE m.starts_on = ANY($2) AND m.void_from IS NULL AND at.club_id = ANY($1)",
    },
    Number {
        code: CANCELLED,
        name: "Cancelled",
        about: "Memberships somebody asked to end on this day, whatever their last day is. It stays counted when it is taken back later.",
        needs: "memberships.read",
        also: &[also("taken_back", "Taken back")],
        // Found by the moment first, two days around the day, and then by the day of the club. OFFSET 0 keeps that order:
        // the other way round every cancellation there ever was is held against every club.
        counted: "SELECT DISTINCT ON (c.membership_id, d.day) c.membership_id AS about, at.club_id, d.day, 1::bigint AS value,
              ARRAY[(c.state = 'undone')::int]::bigint[] AS parts
            FROM unnest($2::date[]) d (day)
            CROSS JOIN LATERAL (SELECT membership_id, number, state, made_at FROM memberships.membership_change WHERE kind IN ('cancel', 'buy_out', 'cool_off')
              AND made_at >= (d.day::timestamp AT TIME ZONE 'UTC') - interval '14 hours' AND made_at < (d.day::timestamp AT TIME ZONE 'UTC') + interval '36 hours' OFFSET 0) c
            CROSS JOIN LATERAL (SELECT coalesce((SELECT (t.details ->> 'from_club')::uuid FROM memberships.membership_change t
              WHERE t.membership_id = m.id AND t.kind = 'transfer_club' AND t.state = 'done' AND t.settled_at > c.made_at ORDER BY t.number LIMIT 1), m.club_id) AS club_id
              FROM memberships.membership m WHERE m.id = c.membership_id OFFSET 0) at
            CROSS JOIN LATERAL (SELECT zone_moments, zone_offsets FROM platform.club WHERE id = at.club_id OFFSET 0) k
            WHERE platform.local(c.made_at, k.zone_moments, k.zone_offsets)::date = d.day AND at.club_id = ANY($1)
            ORDER BY c.membership_id, d.day, c.number DESC",
    },
    Number {
        code: ATTENDANCE,
        name: "Class attendance",
        about: "People marked as there, in the classes, courses, camps, leagues and open times of this day. Appointments are not counted. Somebody in two classes counts twice.",
        needs: "schedule.read",
        also: &[
            also("classes", "Classes"),
            also("places", "Places"),
            also("booked", "Booked"),
            also("no_shows", "No-shows"),
            also("late_cancellations", "Late cancellations"),
            also("not_marked", "Classes not marked"),
        ],
        counted: concat!(
            "SELECT s.id AS about, s.club_id, s.on_date AS day, s.came::bigint AS value, ARRAY[1, s.capacity, s.taken, s.missed, s.cancelled_late, ",
            classes!(not_marked),
            "::int]::bigint[] AS parts FROM ",
            classes!(from),
            " WHERE ",
            classes!(which)
        ),
    },
];

/// Only the members report counts it, so it is in no list of numbers. Its rows are asked for like the others.
static LEFT: Number = Number {
    code: "left",
    name: "Left",
    about: "Memberships whose last day was this day, at the club where they were then.",
    needs: "memberships.read",
    also: &[],
    counted: "SELECT m.id AS about, at.club_id, m.ends_on AS day, 1::bigint AS value, '{}'::bigint[] AS parts
        FROM memberships.membership m
        CROSS JOIN LATERAL (SELECT coalesce((SELECT (c.details ->> 'from_club')::uuid FROM memberships.membership_change c
          WHERE c.membership_id = m.id AND c.kind = 'transfer_club' AND c.state = 'done' AND c.effective_on > m.ends_on ORDER BY c.number LIMIT 1), m.club_id) AS club_id) at
        WHERE m.ends_on = ANY($2) AND m.void_from IS NULL AND at.club_id = ANY($1)",
};

/// Only the coaches report counts it, for one coach at a time, so a class with two of them never stands twice.
static TAUGHT: Number = Number {
    code: "taught",
    name: "Hours in class",
    about: "The minutes of each class, course and appointment a coach led, assisted or covered, that was held and is over.",
    needs: "schedule.write",
    also: &[],
    counted: concat!(
        "SELECT s.id AS about, s.club_id, s.on_date AS day, (extract(epoch FROM s.ends_at - s.starts_at) / 60)::bigint AS value,
          ARRAY[1, s.capacity, s.taken, s.missed, s.cancelled_late, ",
        classes!(not_marked),
        "::int]::bigint[] AS parts FROM bookings.session s WHERE ",
        classes!(which),
        " AND s.ends_at <= now()"
    ),
};

impl Number {
    /// The query of a number, added up for each club and day.
    pub(super) fn summed(&self) -> String {
        format!(
            "SELECT club_id, day, sum(value)::bigint AS value, count(*) AS things, {} AS parts FROM ({}) x GROUP BY club_id, day",
            self.parts(),
            self.counted
        )
    }

    /// The parts are added up one by one, as an array cannot be.
    pub(super) fn parts(&self) -> String {
        let parts: Vec<String> = (1..=self.also.len()).map(|n| format!("sum(x.parts[{n}])::bigint")).collect();
        format!("ARRAY[{}]::bigint[]", parts.join(", "))
    }
}

pub fn find(code: &str) -> Option<&'static Number> {
    NUMBERS.iter().chain([&LEFT, &TAUGHT]).find(|n| n.code == code)
}
