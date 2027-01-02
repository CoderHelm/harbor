//! What a step of the database brings is open to the program at the same moment.
//!
//! `src/grants.sql` says what the program may do when all steps are there, and names tables that late steps make. While an
//! update is at it, the program from before still works. So each step ends with the rights to what is there by then, in its
//! own transaction. A step only gives. What the program may no longer do is taken away after the last one.

use anyhow::{Context, ensure};
use serde::Serialize;

/// One thing that a user may do, with one table or with all tables of a schema but some.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Right {
    who: String,
    kind: &'static str,
    schema: Option<String>,
    name: Option<String>,
    besides: Vec<String>,
    right: String,
    column: Option<String>,
}

/// SQL for the end of a step: gives each user what the text beside it says, as far as it is there and the user has it not.
pub(super) fn so_far(users: &[(&str, String)]) -> anyhow::Result<String> {
    if users.is_empty() {
        return Ok(String::new());
    }
    let mut all = vec![];
    for (user, grants) in users {
        all.extend(read(user, grants)?);
    }
    let all = serde_json::to_string(&all)?;
    ensure!(!all.contains(['\'', '$', '\\']), "a name in the rights needs quotes");
    // A question about something that is not there is answered with null, and then nothing is given.
    Ok(format!(
        r#"
;
DO $rights$
DECLARE
  w record;
  has boolean;
BEGIN
  PERFORM pg_advisory_xact_lock(hashtextextended('harbor.rights', 0));
  FOR w IN
    SELECT r.who, r.kind, r."right", r."column", x.name
    FROM jsonb_to_recordset('{all}') AS r (who text, kind text, schema text, name text, besides text[], "right" text, "column" text)
      CROSS JOIN LATERAL (SELECT r.name WHERE r.name IS NOT NULL UNION ALL
        SELECT format('%I.%I', r.schema, c.relname) FROM pg_class c WHERE c.relnamespace = to_regnamespace(r.schema)
          AND c.relkind = ANY (CASE r.kind WHEN 'SEQUENCE' THEN '{{S}}' ELSE '{{r,p,v,m,f}}' END::"char"[])) x (name)
    WHERE x.name <> ALL (r.besides)
  LOOP
    has := CASE w.kind
      WHEN 'SCHEMA' THEN has_schema_privilege(w.who, to_regnamespace(w.name), w."right")
      WHEN 'SEQUENCE' THEN has_sequence_privilege(w.who, to_regclass(w.name), w."right")
      WHEN 'FUNCTION' THEN has_function_privilege(w.who, CASE WHEN w.name LIKE '%(%' THEN to_regprocedure(w.name)::oid ELSE to_regproc(w.name)::oid END, w."right")
      ELSE CASE WHEN w."column" IS NULL THEN has_table_privilege(w.who, to_regclass(w.name), w."right")
        ELSE (SELECT has_column_privilege(w.who, a.attrelid, a.attnum, w."right") FROM pg_attribute a
          WHERE a.attrelid = to_regclass(w.name) AND a.attname = w."column" AND NOT a.attisdropped) END
    END;
    IF NOT has THEN
      EXECUTE format('GRANT %s%s ON %s %s TO %I', w."right", ' (' || quote_ident(w."column") || ')', w.kind, w.name, w.who);
    END IF;
  END LOOP;
END $rights$;
"#
    ))
}

/// What a file such as `src/grants.sql` leaves a user with. It fails on anything it does not know, and a test reads the files.
fn read(user: &str, grants: &str) -> anyhow::Result<Vec<Right>> {
    let text: Vec<&str> = grants.lines().map(|l| l.split("--").next().unwrap_or_default()).collect();
    let mut out: Vec<Right> = vec![];
    for statement in text.join(" ").split(';') {
        let statement = statement.split_whitespace().collect::<Vec<_>>().join(" ");
        if statement.is_empty() {
            continue;
        }
        let unknown = || format!("not known in the rights: {statement}");
        let (gives, rest) = match statement.strip_prefix("GRANT ") {
            Some(rest) => (true, rest),
            None => (false, statement.strip_prefix("REVOKE ").with_context(unknown)?),
        };
        let (what, who) = rest.rsplit_once(if gives { " TO " } else { " FROM " }).with_context(unknown)?;
        let (rights, on) = what.split_once(" ON ").with_context(unknown)?;
        ensure!(who == user, "{}", unknown());
        let (kind, whole, names) = [
            ("ALL TABLES IN SCHEMA ", "TABLE", true),
            ("ALL SEQUENCES IN SCHEMA ", "SEQUENCE", true),
            ("SCHEMA ", "SCHEMA", false),
            ("SEQUENCE ", "SEQUENCE", false),
            ("FUNCTION ", "FUNCTION", false),
        ]
        .into_iter()
        .find_map(|(words, kind, whole)| Some((kind, whole, on.strip_prefix(words)?)))
        .unwrap_or(("TABLE", false, on));
        for name in listed(names) {
            ensure!(!name.contains(' ') || kind == "FUNCTION", "{}", unknown());
            for right in listed(rights) {
                let (right, columns) = match right.split_once(" (") {
                    Some((right, columns)) => (right, listed(columns.trim_end_matches(')')).into_iter().map(Some).collect()),
                    None => (right, vec![None]),
                };
                ensure!(right.chars().all(|c| c.is_ascii_uppercase()), "{}", unknown());
                if gives {
                    ensure!(right != "ALL", "say which rights: {statement}");
                    out.extend(columns.into_iter().map(|column| Right {
                        who: user.into(),
                        kind,
                        schema: whole.then(|| name.into()),
                        name: (!whole).then(|| name.into()),
                        besides: vec![],
                        right: right.into(),
                        column: column.map(Into::into),
                    }));
                    continue;
                }
                ensure!(columns == [None], "{}", unknown());
                let schema = if whole { name } else { name.split('.').next().unwrap_or_default() };
                let taken = |r: &Right| {
                    let the_same = r.name.as_deref() == Some(name) || whole && r.name.as_deref().and_then(|n| n.split('.').next()) == Some(schema);
                    r.kind == kind && (right == "ALL" || r.right == right) && (the_same || whole && r.schema.as_deref() == Some(schema))
                };
                out.retain(|r| !taken(r));
                for r in out.iter_mut().filter(|r| r.kind == kind && (right == "ALL" || r.right == right) && r.schema.as_deref() == Some(schema)) {
                    r.besides.push(name.into());
                }
            }
        }
    }
    Ok(out)
}

/// The parts between commas, where a comma in brackets does not count.
fn listed(text: &str) -> Vec<&str> {
    let mut depth = 0;
    let between = |c: char| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        c == ',' && depth == 0
    };
    text.split(between).map(str::trim).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In short: `SELECT a.b`, `SELECT a.b.column` or `SELECT all of a but a.b`.
    fn short(grants: &str) -> Vec<String> {
        let say = |r: Right| match (r.name, r.column) {
            (Some(name), None) => format!("{} {name}", r.right),
            (Some(name), Some(column)) => format!("{} {name}.{column}", r.right),
            _ => format!("{} all of {} but {}", r.right, r.schema.unwrap_or_default(), r.besides.join(" ")),
        };
        read("ada", grants).unwrap().into_iter().map(say).collect()
    }

    #[test]
    fn every_line_of_the_rights_is_understood() {
        for (user, grants) in crate::db::USERS {
            assert!(read(user, grants).unwrap().len() > 20, "{user}");
        }
    }

    #[test]
    fn what_is_taken_is_never_given() {
        let grants = "GRANT SELECT, UPDATE ON ALL TABLES IN SCHEMA a, b TO ada; -- all of it; \n REVOKE UPDATE ON a.log FROM ada;
            GRANT DELETE ON a.one, b.two TO ada; REVOKE DELETE ON b.two FROM ada;";
        assert_eq!(short(grants), ["SELECT all of a but ", "UPDATE all of a but a.log", "SELECT all of b but ", "UPDATE all of b but ", "DELETE a.one"]);
        let anew = "GRANT SELECT ON a.x, ab.y TO ada; REVOKE ALL ON ALL TABLES IN SCHEMA a FROM ada; GRANT SELECT, UPDATE (id, name) ON a.z TO ada;";
        assert_eq!(short(anew), ["SELECT ab.y", "SELECT a.z", "UPDATE a.z.id", "UPDATE a.z.name"]);
        assert_eq!(short("GRANT EXECUTE ON FUNCTION a.f(uuid, text), a.g TO ada"), ["EXECUTE a.f(uuid, text)", "EXECUTE a.g"]);
    }

    #[test]
    fn what_is_not_understood_is_said() {
        for grants in [
            "GRANT SELECT ON a.b TO ben",
            "ALTER TABLE a.b OWNER TO ada",
            "GRANT ALL ON a.b TO ada",
            "REVOKE UPDATE (id) ON a.b FROM ada",
            "GRANT USAGE ON TYPE a.b TO ada",
        ] {
            assert!(read("ada", grants).is_err(), "{grants}");
        }
    }
}
