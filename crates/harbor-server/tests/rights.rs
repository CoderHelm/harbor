//! The program runs as a database user that may delete from few tables. The tests run as the owner, who may
//! delete from all, so a right that was forgotten shows only here.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::fs::{read_dir, read_to_string};
use std::path::Path;

/// Only the program that keeps the databases of teams and copies deletes these, and it owns them.
const OWNER_ONLY: [&str; 4] = ["platform.place", "platform.team", "platform.team_copy", "platform.team_database"];

fn deleted_from(folder: &Path, out: &mut BTreeSet<String>) {
    for entry in read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            deleted_from(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let source = read_to_string(&path).unwrap();
            for after in source.split("DELETE FROM ").skip(1) {
                let table: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.')).collect();
                if table.split_once('.').is_some_and(|(_, name)| !name.is_empty()) {
                    out.insert(table);
                }
            }
        }
    }
}

#[test]
fn the_program_may_delete_what_it_deletes() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let grants = read_to_string(src.join("grants.sql")).unwrap();
    let may: BTreeSet<&str> =
        grants.lines().filter_map(|l| l.strip_prefix("GRANT DELETE ON ")?.split_once(" TO harbor_app")).flat_map(|(tables, _)| tables.split(", ")).collect();
    let mut deleted = BTreeSet::new();
    deleted_from(&src, &mut deleted);
    assert!(deleted.len() > 20, "{deleted:?}");
    let without: Vec<&String> = deleted.iter().filter(|t| !may.contains(t.as_str()) && !OWNER_ONLY.contains(&t.as_str())).collect();
    assert!(without.is_empty(), "Give the right to delete in src/grants.sql: {without:?}");
}
