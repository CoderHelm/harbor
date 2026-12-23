//! Two types with one name become one in the API description, without a word, and clients get the wrong shape.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs::{read_dir, read_to_string};
use std::path::{Path, PathBuf};

/// The names a file gives to the API description. It reads what rustfmt writes: attributes first, then the type on its own line.
fn names(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut attributes = String::new();
    for line in source.lines().map(str::trim) {
        if line.starts_with("//") {
            continue;
        }
        let item = line.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ").trim_start_matches("pub ");
        match item.strip_prefix("struct ").or_else(|| item.strip_prefix("enum ")) {
            Some(rest) => {
                let own = rest.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap();
                let given = attributes.split_once("schema(as = ").map(|(_, after)| after.split([',', ')']).next().unwrap().rsplit("::").next().unwrap());
                if attributes.contains("ToSchema") {
                    found.push(given.unwrap_or(own).trim().to_string());
                }
                attributes.clear();
            }
            // A line that ends a statement or a block ends the attributes too.
            None if line.ends_with([';', '{', '}']) => attributes.clear(),
            None => attributes.push_str(line),
        }
    }
    found
}

fn clashes(files: &[(String, String)]) -> Vec<String> {
    let mut by_name: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (file, source) in files {
        for name in names(source) {
            by_name.entry(name).or_default().push(file);
        }
    }
    by_name.into_iter().filter(|(_, files)| files.len() > 1).map(|(name, files)| format!("{name} is in {}", files.join(" and "))).collect()
}

fn rust_files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_two_types_share_a_name_in_the_api_description() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut paths = Vec::new();
    for each in read_dir(crates).unwrap() {
        let source = each.unwrap().path().join("src");
        if source.is_dir() {
            rust_files(&source, &mut paths);
        }
    }
    paths.sort();
    let files: Vec<_> = paths.iter().map(|p| (p.strip_prefix(crates).unwrap().display().to_string(), read_to_string(p).unwrap())).collect();
    assert!(files.iter().flat_map(|(_, source)| names(source)).any(|n| n == "Problem"), "the types are found at all");
    let clashes = clashes(&files);
    assert!(clashes.is_empty(), "Rename one of each, or give it another name with #[schema(as = ...)]:\n{}", clashes.join("\n"));
}

#[test]
fn a_shared_name_is_found_and_another_name_settles_it() {
    let file = |name: &str, source: &str| (name.to_string(), source.to_string());
    let one = file("a.rs", "#[derive(Serialize, ToSchema)]\npub struct Item {\n}\n");
    let two = file("b.rs", "#[derive(\n    Serialize,\n    ToSchema,\n)]\n/// With words between.\n#[serde(tag = \"kind\")]\npub(crate) enum Item {\n}\n");
    let other = file("c.rs", "#[derive(ToSchema)]\n#[schema(as = shop::OtherItem)]\nstruct Item {\n}\n");
    let inside = file("d.rs", "#[derive(Debug)]\npub struct Item;\n");
    assert_eq!(clashes(&[one.clone(), two, other.clone(), inside.clone()]), ["Item is in a.rs and b.rs"]);
    assert!(clashes(&[one, other, inside]).is_empty());
}

/// The statements that read or give back every column of a table of `billing`, whatever it is called in them.
fn reads_whole(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    // Between two quotes is one statement, or something that is none.
    for text in source.split('"') {
        let words: Vec<&str> = text.split(|c: char| !(c.is_ascii_alphanumeric() || "_.*{}".contains(c))).filter(|w| !w.is_empty()).collect();
        let table = |w: &&&str| w.starts_with("billing.") && !w.ends_with('*');
        for (n, word) in words.iter().enumerate() {
            let before = n.checked_sub(1).map_or("", |b| words[b]);
            let whole = match word.strip_suffix(".*") {
                Some(name) => words.iter().enumerate().any(|(t, w)| {
                    let called = words.get(t + 1).filter(|w| **w != "AS").or(words.get(t + 2));
                    table(&w) && (*w == name || called == Some(&name))
                }),
                None if *word == "*" && before == "RETURNING" => words[..n].iter().rev().find(|w| w.contains('.')).is_some_and(|w| table(&w)),
                None if *word == "*" && ["SELECT", "DISTINCT"].contains(&before) => {
                    words[n..].iter().position(|w| *w == "FROM").and_then(|f| words.get(n + f + 1)).is_some_and(|w| table(&w))
                }
                None => false,
            };
            if whole {
                found.push(words[n.saturating_sub(1)..(n + 4).min(words.len())].join(" "));
            }
        }
    }
    found
}

/// A connection keeps how such a statement reads the table. An update that adds a column breaks it for a server that is
/// at work, also between asking a provider for money and writing down what it answered.
#[test]
fn no_statement_reads_a_table_of_billing_whole() {
    let mut paths = Vec::new();
    rust_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut paths);
    let found: Vec<String> = paths.iter().flat_map(|p| reads_whole(&read_to_string(p).unwrap()).into_iter().map(|s| format!("{}: {s}", p.display()))).collect();
    assert!(found.is_empty(), "Name the columns:\n{}", found.join("\n"));
}

#[test]
fn a_statement_that_reads_a_table_whole_is_found() {
    for sql in [
        r#"query("SELECT * FROM billing.payment WHERE id = $1")"#,
        r#"query("SELECT DISTINCT * FROM billing.payment")"#,
        r#"query("INSERT INTO billing.payment (id) VALUES ($1) RETURNING *")"#,
        r#"query("SELECT p.*, c.name FROM platform.club c JOIN billing.payment p ON p.club_id = c.id")"#,
        r#"query("SELECT p.* FROM billing.payment AS p")"#,
        r#"query("UPDATE billing.payment SET state = 'paid' RETURNING billing.payment.*")"#,
    ] {
        assert_eq!(reads_whole(sql).len(), 1, "{sql}");
    }
    for sql in [
        r#"query("SELECT count(*) FROM billing.payment")"#,
        r#"query("SELECT x.* FROM (SELECT p.id FROM billing.payment p) x")"#,
        r#"query("SELECT * FROM (SELECT id FROM billing.payment) y")"#,
        r#"query("SELECT 2 * amount_minor FROM billing.payment")"#,
    ] {
        assert!(reads_whole(sql).is_empty(), "{sql}");
    }
}

/// Released servers read these whole, and one can still be at work while an update is applied.
const READ_WHOLE_BEFORE: &[&str] = &["billing.club_settings", "platform.export"];

#[test]
fn a_table_that_released_servers_read_whole_keeps_its_columns() {
    for file in read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations")).unwrap() {
        let path = file.unwrap().path();
        let sql = read_to_string(&path).unwrap();
        let words: Vec<&str> = sql.split_whitespace().collect();
        for w in words.windows(5).filter(|w| w[0] == "ALTER" && w[1] == "TABLE") {
            let table = w[2..].iter().find(|w| w.contains('.')).copied().unwrap_or_default();
            assert!(!READ_WHOLE_BEFORE.contains(&table), "{} changes {table}. Put new columns into a table of their own.", path.display());
        }
    }
}
