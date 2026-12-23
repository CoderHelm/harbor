//! The page in the docs that says what is held. A test keeps it current.

use std::fmt::Write as _;

use super::{End, Held, PURPOSES, Purpose, all, stores::STORES};

fn end(h: &Held) -> String {
    let stays = match h.end {
        End::Goes => "Deleted".into(),
        End::Loose(_) => "Stays without the person, for the numbers in reports".into(),
        End::Books(now, later) => match (now.is_empty(), later.is_empty()) {
            (true, true) => "Stays for the books. It has numbers, days and codes only".into(),
            (false, true) => "Stays for the books. What was written in words goes at once".into(),
            (true, false) => "Stays for the books. Names go when the club's years are over".into(),
            (false, false) => "Stays for the books. What they do not need goes at once, names go when the club's years are over".into(),
        },
        End::Papers => "Stays for the years the club chose for its kind, then deleted".into(),
        End::Shell => "Its id stays, for the books that point at it. Everything else goes".into(),
        End::Log => "The line stays. What it says about the person goes".into(),
        End::Stays(why) => format!("Stays. {why}"),
        End::NotAPerson if h.see.is_empty() => String::new(),
        End::NotAPerson => "Stays. It hangs on a row that no longer names the person".into(),
    };
    match h.end {
        End::Books(..) if !h.keeps.is_empty() => {
            format!("{stays}. Kept until then: {}", h.keeps.split_whitespace().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", "))
        }
        _ => stays,
    }
}

pub fn written() -> String {
    let mut out = String::from(
        "<!-- Written from crates/harbor-server/src/privacy/held. Change that instead: a test compares the two. -->\n\n\
         # What Harbor holds about people\n\n\
         Every table, file, queue, log and copy that can say something about a person, why it is there, and what becomes of it when the person is erased. [Privacy](spec/19-privacy.md) explains the rest.\n",
    );
    for purpose in PURPOSES.iter().filter(|p| !matches!(p, Purpose::Staff | Purpose::Teams | Purpose::Club)) {
        let rows: Vec<&Held> = all().filter(|h| h.purpose == *purpose && h.is_about_a_person()).collect();
        if rows.is_empty() {
            continue;
        }
        let _ = write!(out, "\n## {}\n\n{}.\n\n| What | Table | When the person is erased |\n| --- | --- | --- |\n", purpose.title(), purpose.why());
        for h in rows {
            let _ = writeln!(out, "| {} | `{}` | {} |", h.what, h.table, end(h));
        }
    }
    out.push_str("\n## Files, queues, logs and copies\n\n| What | Where | Kept | When the person is erased |\n| --- | --- | --- | --- |\n");
    for s in STORES {
        let place = if s.place.is_empty() { "At AWS".into() } else { format!("`{}`", s.place) };
        let _ = writeln!(out, "| {} | {place} | {} | {} |", s.what, s.kept, s.erased);
    }
    out.push_str(
        "\n## Staff, companies and teams\n\nThese name people who are no members. Erasing a member leaves them alone.\n\n| What | Table | Columns that name somebody |\n| --- | --- | --- |\n",
    );
    for h in all().filter(|h| !h.is_about_a_person() && !h.others.is_empty()) {
        let _ = writeln!(out, "| {} | `{}` | {} |", h.what, h.table, h.others.replace(' ', ", "));
    }
    out.push_str("\nMany tables also say which member of staff did something, with an id and a name.\n");
    out
}
