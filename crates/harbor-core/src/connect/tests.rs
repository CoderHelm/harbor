#![allow(clippy::unwrap_used)]

use chrono::TimeZone;

use super::sql::FUNCTIONS;
use super::*;
use crate::zone::Zone;

fn zone(name: &str) -> Zone {
    name.parse().unwrap()
}

const DESK: &str = r#"
version = 1
source = "harbour-desk"
engine = "postgres"

[fresh]
select = "SELECT max(finished) FROM desk.refreshes"
at_most_minutes = 90

[files.clubs]
select = "SELECT site_no AS id, title AS name, tz AS time_zone, 'USD' AS currency, 'US' AS country FROM desk.sites"

[files.memberships]
select = """
SELECT a.no AS id, a.product AS plan_id, a.site AS club_id, a.owner AS payer_person_id, 'active' AS state,
  a.begins AS starts_on, a.cents AS amount, 'USD' AS currency, a.touched AS _changed
FROM desk.agreements a"""
days = { starts_on = "America/New_York" }
clocks = { starts_on = "UTC", _changed = "America/New_York" }
minor = ["amount"]

[[checks]]
file = "memberships"
sum = "amount"
select = "SELECT sum(cents) FROM desk.agreements"
"#;

fn memberships(recipe: &Recipe) -> &Pull {
    recipe.files.iter().find(|f| f.name == "memberships").unwrap()
}

#[test]
fn a_recipe_is_read_in_loading_order() {
    let r = Recipe::parse(DESK).unwrap();
    assert_eq!(r.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["clubs", "memberships"]);
    assert_eq!((r.source.as_str(), r.engine, r.checks.len()), ("harbour-desk", Engine::Postgres, 1));
    assert_eq!(r.look_back.num_minutes(), 1440);
}

#[test]
fn a_recipe_says_what_is_wrong_with_it() {
    for (from, to, says) in [
        ("version = 1", "version = 2", "written for version 2"),
        ("harbour-desk", "harbor", "source:"),
        ("[files.clubs]", "[files.sites]", "files.sites: there is no such file"),
        ("America/New_York", "New York", "New York is not a time zone"),
        ("minor = [\"amount\"]", "minor = [\"state\"]", "state is not an amount"),
        ("days = { starts_on", "days = { state", "state is not a column"),
        ("file = \"memberships\"", "file = \"people\"", "does not read that file"),
        ("at_most_minutes", "most_minutes", "most_minutes"),
        ("SELECT max(finished)", "DELETE", "fresh: the SELECT"),
    ] {
        let told = Recipe::parse(&DESK.replace(from, to)).unwrap_err();
        assert!(told.contains(says), "{told}");
    }
}

fn refused(sql: &str) -> String {
    let both = [Engine::Postgres, Engine::Mysql].map(|e| Select::parse(sql, e));
    both.into_iter().map(|r| r.expect_err(sql)).collect()
}

#[test]
fn only_one_plain_select_passes() {
    for sql in [
        "",
        "DELETE FROM a",
        "UPDATE a SET b = 1",
        "INSERT INTO a VALUES (1)",
        "DROP TABLE a",
        "CREATE TABLE a (b int)",
        "TRUNCATE a",
        "SELECT 1; SELECT 2",
        "SELECT 1; DROP TABLE a",
        "SELECT a INTO b FROM c",
        "SELECT a FROM b FOR UPDATE",
        "SELECT a FROM b FOR SHARE",
        "WITH a AS (DELETE FROM b RETURNING c) SELECT c FROM a",
        "WITH a AS (INSERT INTO b VALUES (1) RETURNING c) SELECT c FROM a",
        "WITH RECURSIVE a AS (SELECT 1 AS n UNION ALL SELECT n FROM a) SELECT n FROM a",
        "SELECT pg_sleep(1)",
        "SELECT pg_read_file('a')",
        "SELECT lo_import('a')",
        "SELECT nextval('a')",
        "SELECT setval('a', 1)",
        "SELECT set_config('a', 'b', false)",
        "SELECT pg_terminate_backend(1)",
        "SELECT dblink_exec('a', 'b')",
        "SELECT load_file('a')",
        "SELECT sleep(1)",
        "SELECT benchmark(1, 1)",
        "SELECT get_lock('a', 1)",
        "SELECT own.lower(a) FROM b",
        "SELECT a FROM b WHERE c = (SELECT pg_sleep(1))",
        "SELECT a FROM b ORDER BY pg_sleep(1)",
        "SELECT a FROM b LIMIT (SELECT pg_sleep(1))",
        "SELECT a FROM b GROUP BY pg_sleep(1)",
        "SELECT a FROM b JOIN c ON pg_sleep(1) IS NULL",
        "SELECT CASE WHEN a THEN pg_sleep(1) END FROM b",
        "SELECT sum(a) OVER (PARTITION BY pg_sleep(1)) FROM b",
        "SELECT a FROM generate_series(1, 2) AS a",
        "SELECT usename FROM pg_catalog.pg_shadow",
        "SELECT usename FROM PG_USER",
        "SELECT a FROM mysql.user",
        "SELECT a FROM information_schema.tables",
        "SELECT @a",
        "SELECT @a := 1",
        "SELECT @@version",
        "SELECT a FROM b INTO OUTFILE 'c'",
        "SELECT 'a\\' FROM b",
        "SELECT * FROM a NATURAL JOIN b",
        "VALUES (1)",
        "TABLE a",
        "SHOW TABLES",
        "SET a = 1",
        "CALL a()",
        "EXPLAIN SELECT 1",
        "BEGIN",
        "SELECT CAST(a AS own.kind) FROM b",
        "SELECT CAST('pg_class' AS regclass)",
    ] {
        refused(sql);
    }
    assert!(refused("SELECT pg_sleep(1)").contains("pg_sleep"));
    assert!(Select::parse("COPY a TO PROGRAM 'b'", Engine::Postgres).is_err());
    assert!(Select::parse("SELECT E'a' FROM b", Engine::Postgres).is_err());
    assert!(Select::parse("SELECT a::own.kind FROM b", Engine::Postgres).is_err());
}

#[test]
fn a_hidden_command_in_a_comment_is_not_sent() {
    let sent = Select::parse("SELECT a /*! INTO OUTFILE 'x' */ FROM b -- and more", Engine::Mysql);
    assert!(sent.is_err() || sent.unwrap().sql() == "SELECT a FROM b");
    let sent = Select::parse("SELECT a /* pg_sleep(1) */ FROM b -- and more", Engine::Postgres).unwrap();
    assert_eq!(sent.sql(), "SELECT a FROM b");
}

#[test]
fn everything_a_warehouse_needs_passes_and_stays_as_it_was() {
    for sql in [
        "SELECT a.b AS c FROM d AS a INNER JOIN e AS f ON f.a = a.b LEFT JOIN g ON g.a = f.a CROSS JOIN h",
        "SELECT a FROM b JOIN c USING(d) WHERE e IS NOT NULL AND (f = 'x' OR NOT g) AND h IN ('i', 'j') AND k BETWEEN 1 AND 2",
        "SELECT CASE WHEN a = 'x' THEN 'active' WHEN b IS NULL THEN 'ended' ELSE c END AS d FROM e",
        "SELECT CASE a WHEN 1 THEN 'x' ELSE 'y' END FROM b",
        "SELECT coalesce(nullif(trim(a), ''), 'x') FROM b",
        "SELECT CAST(a AS VARCHAR(20)), CAST(b AS DECIMAL(12,2)), CAST(c AS DATE) FROM d",
        "SELECT a || '-' || b, concat(a, '-', b) FROM c",
        "SELECT a + INTERVAL '1' DAY, b - c, current_date FROM d WHERE a >= DATE '2030-01-01'",
        "SELECT a FROM (SELECT a, row_number() OVER (PARTITION BY b ORDER BY c DESC, d) AS n FROM e) AS f WHERE n = 1",
        "SELECT sum(a) OVER (PARTITION BY b ORDER BY c ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) FROM d",
        "WITH a AS (SELECT b, max(c) AS c FROM d GROUP BY b HAVING count(*) > 1), e AS (SELECT b FROM a) SELECT a.b FROM a JOIN e ON e.b = a.b",
        "SELECT count(*), count(DISTINCT a), sum(b), min(c), max(c), avg(d) FROM e",
        "SELECT a FROM b UNION ALL SELECT c FROM d",
        "SELECT DISTINCT a FROM b ORDER BY a LIMIT 5",
        "SELECT a FROM b WHERE EXISTS (SELECT 1 FROM c WHERE c.a = b.a) AND d NOT LIKE 'x%'",
        "SELECT EXTRACT(YEAR FROM a), round(b, 2), upper(substring(c, 1, 2)) FROM d",
    ] {
        for engine in [Engine::Postgres, Engine::Mysql] {
            let sent = Select::parse(sql, engine).unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(Select::parse(sent.sql(), engine).unwrap(), sent, "{sql}");
        }
    }
    for sql in [
        "SELECT a + INTERVAL '1 day' FROM b",
        "SELECT a::text, b::numeric(12, 2), c AT TIME ZONE 'UTC' FROM d",
        "SELECT dateadd(day, 1, a), convert_timezone('UTC', 'Europe/Lisbon', b), nvl(c, 0), date_trunc('month', d) FROM e",
        "SELECT listagg(a, ' ') WITHIN GROUP (ORDER BY b), string_agg(a, ' ' ORDER BY b) FROM c",
        "SELECT \"Odd Name\" FROM \"My Schema\".\"T\"",
    ] {
        Select::parse(sql, Engine::Postgres).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    for sql in [
        "SELECT date_add(a, INTERVAL 1 DAY), if(b = 1, 'x', 'y'), ifnull(c, 0), date_format(d, '%H:%i') FROM e",
        "SELECT `odd name`, group_concat(a ORDER BY b SEPARATOR ' ') FROM c",
        "SELECT CAST(a AS SIGNED), CAST(b AS CHAR) FROM c",
    ] {
        Select::parse(sql, Engine::Mysql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}

#[test]
fn every_function_can_be_called() {
    let mut sorted = FUNCTIONS.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted, FUNCTIONS);
    for f in FUNCTIONS.iter().filter(|f| !matches!(**f, "current_date" | "current_timestamp")) {
        for name in [(*f).to_string(), f.to_uppercase()] {
            Select::parse(&format!("SELECT {name}(a) FROM b"), Engine::Postgres).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}

#[test]
fn a_part_is_asked_for_from_a_look_back() {
    let r = Recipe::parse(DESK).unwrap();
    let last = chrono::Utc.with_ymd_and_hms(2030, 1, 15, 14, 0, 0).unwrap();
    assert!(memberships(&r).select.changes && !r.files[0].select.changes);
    let from = memberships(&r).since(last, r.look_back);
    let sql = memberships(&r).select.since(from);
    assert!(sql.sql().ends_with("AS harbor_part WHERE _changed >= TIMESTAMP '2030-01-14 09:00:00' OR _changed IS NULL"), "{}", sql.sql());
}

fn cells<'a>(row: &[&'a str]) -> Vec<Option<&'a str>> {
    row.iter().map(|c| Some(*c).filter(|c| *c != "NULL")).collect()
}

const HEADINGS: [&str; 9] = ["id", "plan_id", "club_id", "payer_person_id", "state", "starts_on", "amount", "currency", "_changed"];

fn headings(names: &[&str]) -> Vec<String> {
    names.iter().map(|h| (*h).to_string()).collect()
}

#[test]
fn a_day_kept_as_a_midnight_does_not_move() {
    let r = Recipe::parse(DESK).unwrap();
    let mut shape = Shape::new(memberships(&r), &headings(&HEADINGS)).unwrap();
    assert_eq!(shape.header(), &HEADINGS[..8]);
    for (stored, day) in [
        ("2030-01-15 05:00:00", "2030-01-15"),
        ("2030-07-15 04:00:00", "2030-07-15"),
        ("2030-01-15 05:00:00+00", "2030-01-15"),
        ("2030-01-15 00:00:00-05", "2030-01-15"),
        ("2030-01-15T00:00:00.000-05:00", "2030-01-15"),
        ("2030-01-15", "2030-01-15"),
        ("NULL", ""),
    ] {
        let row = shape.row(&cells(&["7", "p", "c", "x", "active", stored, "12900", "USD", "2030-01-15 09:00:00"])).unwrap();
        assert_eq!(row, ["7", "p", "c", "x", "active", day, "129.00", "USD"], "{stored}");
    }
    let odd = shape.row(&cells(&["7", "p", "c", "x", "active", "next week", "12900", "USD", "NULL"])).unwrap_err();
    assert!(odd.starts_with("row 8: starts_on is not a date"), "{odd}");
}

#[test]
fn a_time_without_a_clock_is_never_guessed() {
    let r = Recipe::parse(&DESK.replace("days = { starts_on = \"America/New_York\" }", "").replace("starts_on = \"UTC\", ", "")).unwrap();
    let mut shape = Shape::new(memberships(&r), &headings(&HEADINGS)).unwrap();
    let odd = shape.row(&cells(&["7", "p", "c", "x", "active", "2030-01-15 00:00:00", "1", "USD", "NULL"])).unwrap_err();
    assert!(odd.contains("does not say in days"), "{odd}");
    assert!(moment("2030-01-15 00:00:00", None).is_err());
}

#[test]
fn a_clock_can_be_in_the_row() {
    let r = Recipe::parse(&DESK.replace("starts_on = \"America/New_York\"", "starts_on = \"row\"")).unwrap();
    let pull = memberships(&r);
    assert!(Shape::new(pull, &headings(&HEADINGS)).is_err());
    let names = headings(&[&HEADINGS[..], &["_zone"]].concat());
    let mut shape = Shape::new(pull, &names).unwrap();
    let mut day = |zone| shape.row(&cells(&["7", "p", "c", "x", "active", "2030-01-15 06:00:00", "1", "USD", "NULL", zone])).map(|r| r[5].clone());
    assert_eq!(day("America/New_York").unwrap(), "2030-01-15");
    assert_eq!(day("America/Los_Angeles").unwrap(), "2030-01-14");
    assert!(day("NULL").unwrap_err().contains("needs a zone"));
}

#[test]
fn an_hour_that_comes_twice_or_never_is_still_a_time() {
    let new_york = Some(zone("America/New_York"));
    let at = |t| moment(t, new_york).unwrap().to_rfc3339();
    assert_eq!(at("2030-11-03 01:30:00"), "2030-11-03T05:30:00+00:00");
    assert_eq!(at("2030-03-10 02:30:00"), "2030-03-10T07:30:00+00:00");
    assert_eq!(at("2030-01-15 09:00:00+05:30"), "2030-01-15T03:30:00+00:00");
}

#[test]
fn money_is_exact_or_stops_the_read() {
    let r = Recipe::parse(DESK).unwrap();
    let mut shape = Shape::new(memberships(&r), &headings(&HEADINGS)).unwrap();
    let mut amount = |cents, currency| shape.row(&cells(&["7", "p", "c", "x", "active", "2030-01-15", cents, currency, "NULL"])).map(|r| r[6].clone());
    assert_eq!(amount("12900", "USD").unwrap(), "129.00");
    assert_eq!(amount("-5.0000", "usd").unwrap(), "-0.05");
    assert_eq!(amount("1500", "JPY").unwrap(), "1500");
    for odd in ["129.5", "1e3", "12,900", "$5", "NaN"] {
        assert!(amount(odd, "USD").is_err(), "{odd}");
    }
    assert_eq!(shape.sums, [("amount".to_string(), (12_900 - 5 + 1500) * 1_000_000 + 129_500_000)]);
    assert_eq!(exact("0.1").unwrap() + exact("0.2").unwrap(), exact("0.30").unwrap());
}

#[test]
fn a_lost_or_unknown_column_stops_the_read() {
    let r = Recipe::parse(DESK).unwrap();
    let told = |names: &[&str]| Shape::new(memberships(&r), &headings(names)).err().unwrap();
    assert_eq!(told(&HEADINGS[1..]), "the column id is missing");
    assert!(told(&[&HEADINGS[..], &["nickname"]].concat()).starts_with("nickname is not a column of memberships.csv"));
    assert_eq!(told(&[&HEADINGS[..], &["ID"]].concat()), "the column id is there twice");
}

#[test]
fn the_page_about_recipes_is_current() {
    let page = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/recipe.md")).unwrap();
    let list: Vec<_> = FUNCTIONS.iter().map(|f| format!("`{f}`")).collect();
    assert!(page.contains(&format!("and no others: {}\n", list.join(", "))));
    let example = page.split("```toml\n").nth(1).unwrap().split("```").next().unwrap();
    assert_eq!(Recipe::parse(example).unwrap().files.len(), 5);
}

fn found(table: &str, columns: &[(&str, &str)], rows: &[&[&str]]) -> Found {
    Found {
        schema: "front desk".into(),
        table: table.into(),
        columns: columns.iter().map(|(name, kind)| FoundColumn { name: (*name).into(), kind: (*kind).into() }).collect(),
        rows: rows.iter().map(|r| r.iter().map(|c| (*c).to_string()).collect()).collect(),
    }
}

#[test]
fn a_first_recipe_is_proposed_and_can_be_read() {
    let tables = [
        found(
            "Members",
            &[("Member Number", "bigint"), ("First Name", "text"), ("Last Name", "text"), ("Birth Date", "timestamp without time zone"), ("Shoe", "text")],
            &[&["1", "Ada", "Moss", "1980-02-03 05:00:00", "38"], &["2", "Ben", "Moss", "1990-07-04 04:00:00", "44"]],
        ),
        found("wiring", &[("k", "text"), ("v", "text")], &[&["a", "b"]]),
    ];
    let text = propose("front-desk", Engine::Postgres, zone("America/New_York"), &tables).unwrap();
    let r = Recipe::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert_eq!(r.files.len(), 1, "{text}");
    let pull = &r.files[0];
    assert_eq!((pull.name.as_str(), pull.spec.is_none()), ("Members", true));
    assert_eq!(pull.clocks["Birth Date"], Clock::Zone(zone("UTC")));
    assert!(text.contains("# Not used: Shoe"), "{text}");
    let matching = r.matching.as_ref().unwrap();
    assert_eq!((matching.tables[0].name.as_str(), matching.tables[0].subject), ("Members.csv", crate::bring::Subject::People));
    let mut shape = Shape::new(pull, &headings(&["Member Number", "First Name", "Last Name", "Birth Date"])).unwrap();
    assert_eq!(shape.row(&cells(&["1", "Ada", "Moss", "1980-02-03 05:00:00"])).unwrap(), ["1", "Ada", "Moss", "1980-02-03"]);
    assert!(propose("front-desk", Engine::Postgres, zone("UTC"), &tables[1..]).is_none());
}

#[test]
fn a_time_in_a_table_of_theirs_is_never_cut_to_a_day() {
    let text = "version = 1\nsource = \"front-desk\"\nengine = \"postgres\"\n[tables.members]\nselect = \"SELECT no, joined FROM members\"\n";
    let r = Recipe::parse(text).unwrap();
    let mut shape = Shape::new(&r.files[0], &headings(&["no", "joined"])).unwrap();
    assert_eq!(shape.row(&cells(&["1", "2030-01-15"])).unwrap(), ["1", "2030-01-15"]);
    let odd = shape.row(&cells(&["1", "2030-01-15 05:00:00"])).unwrap_err();
    assert!(odd.contains("joined is a time"), "{odd}");
}
