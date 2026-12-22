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
