//! Every route that changes something leaves a line that says who did it and what, in words.
//! A route that leaves none has a place in `NO_LINE` with the reason.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;

/// Routes that take more than a GET and leave no line, and why.
const NO_LINE: &[(&str, &str)] = &[
    ("takeWaiting", "it says which desk helps whom, until they are helped"),
    ("leaveWaiting", "it says which desk helps whom, until they are helped"),
    ("checkImport", "it reads files that are not moved in yet"),
    ("lookAtRegionChange", "it saves nothing"),
    ("sendMachineReport", "a machine says how its devices are"),
    ("askAboutSale", "it says what became of a sale that was sent"),
    ("lockSession", "it covers a screen and takes nothing away"),
    ("readEmergencyNotices", "it marks a notice as read, for the person who read it"),
    ("exportList", "the line is written when the file is ready, with what is in it"),
    ("tryMapping", "it saves nothing"),
    ("askForPasskey", "it only begins, and what comes of it is written"),
    ("checkSetupSteps", "it only looks at what is done"),
    ("makeMySignLink", "the line is written by what makes the link, which a test can replace"),
    ("makeMyPaymentPage", "the line is written by what makes the page, which a test can replace"),
    ("previewMyChange", "it saves nothing"),
    ("changeMyMembership", "the line is written by what makes the change, which a test can replace"),
    ("previewMessage", "it saves nothing"),
    ("checkSender", "it only looks at what the sender has set up"),
    ("addImage", "it only asks where to send the file, and the line is written once it is here"),
    ("readMethodLink", "it only shows the page of a link"),
    ("openAccount", "it gives the account of a payer, which is empty when it is new"),
    ("pretendToStore", "it is the pretend provider, and what it answers is written"),
    ("pretendToPay", "it is the pretend provider, and what it answers is written"),
    ("lookAtGiftCard", "it only says what is left on a card"),
    ("lookAtBillingDays", "it saves nothing"),
];

fn files(at: &Path, all: &mut Vec<(PathBuf, String)>) {
    for entry in std::fs::read_dir(at).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, all);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap().to_string();
            all.push((path, code));
        }
    }
}

/// The functions of the server, and which of them call which others.
struct Code {
    /// By name: the file of each function that is called so, and what stands in it.
    functions: BTreeMap<String, Vec<(PathBuf, String)>>,
    /// The words in the `use` lines of each file.
    uses: BTreeMap<PathBuf, BTreeSet<String>>,
    /// The name of each route that changes something, its file and its function.
    routes: Vec<(String, PathBuf, String)>,
    call: Regex,
    writes: Regex,
}

impl Code {
    fn read() -> Self {
        let mut all = Vec::new();
        files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
        let begins = Regex::new(r"(?m)^( *)(?:pub(?:\([a-z]+\))? )?(?:async )?fn (\w+)").unwrap();
        let brings = Regex::new(r"(?m)^(?:pub(?:\([a-z]+\))? )?use [^;]*;").unwrap();
        let route =
            Regex::new(r#"(?s)#\[utoipa::path\((\w+), path = "[^"]+", operation_id = "(\w+)".*?\n(?:#\[[^\n]*\n)*pub(?:\([a-z]+\))? async fn (\w+)"#).unwrap();
        let word = Regex::new(r"\w+|\*").unwrap();
        let (mut functions, mut uses, mut routes) = (BTreeMap::<String, Vec<_>>::new(), BTreeMap::new(), Vec::new());
        for (path, code) in &all {
            for f in begins.captures_iter(code) {
                let rest = &code[f.get(0).unwrap().end()..];
                let body = rest.find(&format!("\n{}}}", &f[1])).map_or(rest, |end| &rest[..end]);
                functions.entry(f[2].to_string()).or_default().push((path.clone(), body.to_string()));
            }
            let words = brings.find_iter(code).flat_map(|u| word.find_iter(u.as_str()).map(|w| w.as_str().to_string()).collect::<Vec<_>>());
            uses.insert(path.clone(), words.collect());
            routes.extend(route.captures_iter(code).filter(|r| &r[1] != "get").map(|r| (r[2].to_string(), path.clone(), r[3].to_string())));
        }
        let call = Regex::new(r"((?:\w+::)*[a-z]\w+)(?:::<[^>]*>)?\(").unwrap();
        Self { functions, uses, routes, call, writes: Regex::new(r"\b(?:audit|all_done|fetched|looked)\(|INTO platform\.audit_log").unwrap() }
    }

    /// The functions a call can mean: those of the module it names, of this file, or of what the file brings in.
    fn meant(&self, file: &Path, call: &str) -> Vec<&(PathBuf, String)> {
        let parts: Vec<&str> = call.split("::").collect();
        let (name, of) = (parts[parts.len() - 1], parts.len().checked_sub(2).map(|n| parts[n]));
        let all = self.functions.get(name).into_iter().flatten();
        let here = |path: &Path| path == file;
        let stem = |path: &Path| path.file_stem().unwrap().to_string_lossy().to_string();
        match of {
            Some(module) if !["super", "self", "Self"].contains(&module) => {
                all.filter(|f| stem(&f.0) == module || (stem(&f.0) == "mod" && f.0.parent().is_some_and(|p| stem(p) == module))).collect()
            }
            of => {
                let own: Vec<_> = all.clone().filter(|f| here(&f.0)).collect();
                if !own.is_empty() {
                    return own;
                }
                let uses = &self.uses[file];
                let near = of.is_some() || uses.contains("*");
                let folder = file.parent().unwrap();
                all.filter(|f| uses.contains(name) || (near && (f.0.parent() == Some(folder) || f.0 == folder.with_extension("rs")))).collect()
            }
        }
    }

    fn writes(&self, file: &Path, body: &str, seen: &mut BTreeSet<(PathBuf, String)>) -> bool {
        if self.writes.is_match(body) {
            return true;
        }
        // A method is not looked for, since its name alone does not say whose it is.
        let own = |at: usize| !body[..at].ends_with(|c: char| c.is_alphanumeric() || "_.:".contains(c));
        let calls: BTreeSet<String> = self.call.captures_iter(body).filter(|c| own(c.get(0).unwrap().start())).map(|c| c[1].to_string()).collect();
        calls.iter().any(|call| {
            let name = call.rsplit("::").next().unwrap();
            self.meant(file, call).into_iter().any(|(path, body)| seen.insert((path.clone(), name.to_string())) && self.writes(path, body, seen))
        })
    }
}

#[test]
fn every_route_that_changes_something_leaves_a_line() {
    let code = Code::read();
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let methods = spec["paths"].as_object().unwrap().values().flat_map(|p| p.as_object().unwrap());
    let all: BTreeSet<&str> = methods.filter(|(method, _)| *method != "get").map(|(_, r): (_, &Value)| r["operationId"].as_str().unwrap()).collect();
    let read: BTreeSet<&str> = code.routes.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(all.difference(&read).collect::<Vec<_>>(), Vec::<&&str>::new(), "this test does not find the function of these");

    let leaves_none = |(_, file, name): &&(String, PathBuf, String)| {
        let (_, body) = code.functions[name].iter().find(|f| f.0 == *file).unwrap();
        !code.writes(file, body, &mut BTreeSet::new())
    };
    let none: BTreeSet<&str> = code.routes.iter().filter(leaves_none).map(|r| r.0.as_str()).collect();
    let said: BTreeSet<&str> = NO_LINE.iter().map(|n| n.0).collect();
    assert_eq!(none.difference(&said).collect::<Vec<_>>(), Vec::<&&str>::new(), "write a line with audit(), or say in NO_LINE why there is none");
    assert_eq!(said.difference(&none).collect::<Vec<_>>(), Vec::<&&str>::new(), "these leave a line by now, or are gone");
}

/// An action without a sentence would read as "Machine code made". It can be chosen before it is written, so every name in a
/// function that writes a line counts, unless it is the name of something else.
#[test]
fn every_action_that_is_written_has_a_sentence() {
    let code = Code::read();
    let schemas = harbor::db::MIGRATIONS.iter().flat_map(|m| m.sql.as_str().split("CREATE SCHEMA ").skip(1).filter_map(|s| s.split(';').next()));
    let schemas: BTreeSet<&str> = schemas.collect();
    let elsewise = |name: &str| {
        let of = name.split('.').next().unwrap();
        // The last one is what a webhook is sent to try it out.
        harbor::auth::PERMISSIONS.contains(&name) || harbor::events::MADE.contains(&name) || schemas.contains(of) || name == "webhook.test"
    };
    let writes = Regex::new(r"\b(?:audit|fetched|looked|noted|told|note|tie_told)\(|INTO platform\.audit_log").unwrap();
    let named = Regex::new(r#""([a-z_]+\.[a-z_]+)""#).unwrap();
    let (mut found, mut missing) = (BTreeSet::new(), BTreeSet::new());
    let functions = code.functions.values().flatten().filter(|(path, body)| !path.components().any(|c| c.as_os_str() == "history") && writes.is_match(body));
    for (path, body) in functions {
        for name in named.captures_iter(body).map(|n| n.get(1).unwrap().as_str()) {
            if harbor::history::words::row(name, None).is_some() {
                found.insert(name.to_string());
            } else if !elsewise(name) {
                missing.insert(format!("{name} in {}", path.file_name().unwrap().to_string_lossy()));
            }
        }
    }
    assert!(found.contains("hand_over.switched_on") && found.len() > 300, "only {} actions are found", found.len());
    assert!(missing.is_empty(), "give these a sentence in src/history/words: {missing:#?}");
}
