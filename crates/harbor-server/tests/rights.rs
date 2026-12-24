//! The program works in the database as a user of its own, who may delete only from the tables that src/grants.sql names.
//! On a developer's machine it works as the owner, where a missing right does not show.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{read_dir, read_to_string};
use std::path::Path;

/// Deleted from only by the part that makes and ends teams, which works as another user.
const OF_TEAMS: [&str; 5] = ["platform.place", "platform.team", "platform.team_copy", "platform.team_database", "platform.{table}"];

/// The tables that a piece of SQL deletes from.
fn deleted(sql: &str) -> Vec<String> {
    let words: Vec<&str> = sql.split_whitespace().filter(|w| *w != "ONLY").collect();
    let after = words.windows(3).filter(|w| w[0].ends_with("DELETE") && w[1] == "FROM").map(|w| w[2]);
    let table = |w: &str| w.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '{' | '}')).collect::<String>();
    after.map(table).filter(|t| t.contains('.')).collect()
}

/// What the functions of a database change do with the rights of whoever calls them. The rest of it runs as the owner.
fn bodies(change: &str) -> Vec<&str> {
    let parts: Vec<&str> = change.split("$$").collect();
    let as_caller = |at: usize| {
        let head = parts[at - 1].rsplit(';').next().unwrap();
        let tail = parts.get(at + 1).and_then(|t| t.split(';').next()).unwrap_or_default();
        head.contains("FUNCTION") && !head.contains("SECURITY DEFINER") && !tail.contains("SECURITY DEFINER")
    };
    (1..parts.len()).step_by(2).filter(|at| as_caller(*at)).map(|at| parts[at]).collect()
}

fn may_delete(grants: &str) -> BTreeSet<String> {
    let named = grants.split(';').filter_map(|s| s.split_once("GRANT DELETE ON ")?.1.split_once(" TO harbor_app"));
    named.flat_map(|(tables, _)| tables.split(',').map(|t| t.trim().to_string())).collect()
}

fn read(folder: &Path, end: &str, out: &mut Vec<(String, String)>) {
    for entry in read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            read(&path, end, out);
        } else if path.to_str().unwrap().ends_with(end) {
            out.push((path.file_name().unwrap().to_str().unwrap().into(), read_to_string(&path).unwrap()));
        }
    }
}

#[test]
fn the_program_may_delete_wherever_it_does() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (mut code, mut changes) = (Vec::new(), Vec::new());
    read(&here.join("src"), ".rs", &mut code);
    read(&here.join("migrations"), ".sql", &mut changes);
    let may = may_delete(&read_to_string(here.join("src/grants.sql")).unwrap());
    let mut missing: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    let of_code = code.iter().flat_map(|(file, text)| deleted(text).into_iter().map(move |t| (t, file)));
    let of_changes = changes.iter().flat_map(|(file, text)| bodies(text).into_iter().flat_map(deleted).map(move |t| (t, file)));
    for (table, file) in of_code.chain(of_changes).filter(|(t, _)| !may.contains(t) && !OF_TEAMS.contains(&t.as_str())) {
        missing.entry(table).or_default().insert(file);
    }
    assert!(missing.is_empty(), "src/grants.sql lets harbor_app delete from none of these: {missing:#?}");
}

#[test]
fn a_missing_right_is_found() {
    let change = "DELETE FROM people.by_owner; CREATE FUNCTION a() AS $$ WITH x AS (DELETE FROM ONLY people.one RETURNING 1) SELECT 1 $$;
        CREATE FUNCTION b() AS $$ DELETE\nFROM people.two; $$ LANGUAGE sql SECURITY DEFINER; DO $$ BEGIN DELETE FROM people.three; END $$;";
    assert_eq!(bodies(change).into_iter().flat_map(deleted).collect::<Vec<_>>(), ["people.one"]);
    assert_eq!(deleted("\"DELETE FROM people.four WHERE id = $1\""), ["people.four"]);
    let may = may_delete("GRANT DELETE ON a.b, c.d TO harbor_app;\nGRANT SELECT ON e.f TO harbor_app;");
    assert_eq!(may.into_iter().collect::<Vec<_>>(), ["a.b", "c.d"]);
}
