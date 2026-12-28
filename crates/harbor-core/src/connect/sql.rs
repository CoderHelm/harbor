//! The only question Harbor asks another database: one SELECT, made of parts from a short list.
//! What is not on the list is refused, and what is sent is written anew from the parsed parts.

use chrono::NaiveDateTime;
use sqlparser::ast::{
    BinaryOperator, CastKind, DataType, Distinct, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentClause, FunctionArguments, GroupByExpr, Ident,
    InTarget, JoinConstraint, JoinOperator, LimitClause, ObjectName, ObjectNamePart, OrderByExpr, OrderByKind, Query, Select as Body, SelectFlavor, SelectItem,
    SetExpr, Statement, TableAlias, TableFactor, TableWithJoins, UnaryOperator, Value, WildcardAdditionalOptions, WindowFrameBound, WindowType,
};
use sqlparser::dialect::{MySqlDialect, PostgreSqlDialect};
use sqlparser::parser::Parser;

use super::recipe::Engine;

/// Functions that only work out a value from what they are given.
pub(super) const FUNCTIONS: &[&str] = &[
    "abs",
    "avg",
    "btrim",
    "ceil",
    "ceiling",
    "char_length",
    "coalesce",
    "concat",
    "concat_ws",
    "convert_timezone",
    "convert_tz",
    "count",
    "current_date",
    "current_timestamp",
    "date",
    "date_add",
    "date_format",
    "date_part",
    "date_sub",
    "date_trunc",
    "dateadd",
    "datediff",
    "day",
    "dense_rank",
    "first_value",
    "floor",
    "from_unixtime",
    "getdate",
    "greatest",
    "group_concat",
    "hour",
    "if",
    "ifnull",
    "initcap",
    "lag",
    "last_day",
    "last_value",
    "lead",
    "least",
    "left",
    "length",
    "listagg",
    "lower",
    "lpad",
    "ltrim",
    "make_date",
    "max",
    "md5",
    "min",
    "minute",
    "mod",
    "month",
    "now",
    "nullif",
    "nvl",
    "nvl2",
    "rank",
    "regexp_replace",
    "replace",
    "right",
    "round",
    "row_number",
    "rpad",
    "rtrim",
    "second",
    "split_part",
    "str_to_date",
    "string_agg",
    "strpos",
    "substr",
    "substring",
    "substring_index",
    "sum",
    "timestampadd",
    "timestampdiff",
    "to_char",
    "to_date",
    "to_number",
    "to_timestamp",
    "translate",
    "trim",
    "trunc",
    "truncate",
    "upper",
    "year",
];

const TYPES: &[&str] = &[
    "BIGINT",
    "BOOL",
    "BOOLEAN",
    "CHAR",
    "CHARACTER",
    "DATE",
    "DATETIME",
    "DEC",
    "DECIMAL",
    "DOUBLE",
    "FLOAT",
    "INT",
    "INT2",
    "INT4",
    "INT8",
    "INTEGER",
    "INTERVAL",
    "NUMERIC",
    "REAL",
    "SIGNED",
    "SMALLINT",
    "TEXT",
    "TIME",
    "TIMESTAMP",
    "TIMESTAMPTZ",
    "UNSIGNED",
    "UUID",
    "VARCHAR",
];

/// Where databases keep what belongs to themselves.
const OWN_SCHEMAS: &[&str] = &["information_schema", "mysql", "performance_schema", "sys"];

/// One SELECT that was looked at. There is no other way to make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Select {
    sql: String,
    /// It gives a column `_changed`, so it can be asked for only what is new.
    pub changes: bool,
}

type Fit = Result<(), String>;

impl Select {
    pub fn parse(text: &str, engine: Engine) -> Result<Self, String> {
        let parsed = match engine {
            Engine::Postgres => Parser::parse_sql(&PostgreSqlDialect {}, text),
            Engine::Mysql => Parser::parse_sql(&MySqlDialect {}, text),
        };
        let mut parsed = parsed.map_err(|e| format!("could not be understood: {e}"))?;
        let one = match (parsed.pop(), parsed.is_empty()) {
            (Some(Statement::Query(query)), true) => query,
            (Some(_), true) => return no("something other than a SELECT"),
            (Some(_), false) => return no("more than one statement"),
            (None, _) => return Err("is empty".into()),
        };
        query(&one)?;
        Ok(Self { sql: one.to_string(), changes: gives(&one.body, "_changed") })
    }

    /// The same rows, but only those changed since a time on the clock `_changed` is kept in.
    pub fn since(&self, time: NaiveDateTime) -> Self {
        let time = time.format("%Y-%m-%d %H:%M:%S");
        let sql = format!("SELECT * FROM ({}) AS harbor_part WHERE _changed >= TIMESTAMP '{time}' OR _changed IS NULL", self.sql);
        Self { sql, changes: true }
    }

    /// Some columns of a table, by the names the database itself gave them.
    pub fn columns(engine: Engine, schema: &str, table: &str, columns: &[&str], most: Option<usize>) -> Result<Self, String> {
        let mark = if engine == Engine::Mysql { '`' } else { '"' };
        for name in columns.iter().chain([&schema, &table]) {
            ident(&Ident::new(*name))?;
        }
        let columns: Vec<_> = columns.iter().map(|c| format!("{mark}{c}{mark}")).collect();
        let limit = most.map(|n| format!(" LIMIT {n}")).unwrap_or_default();
        Self::parse(&format!("SELECT {} FROM {mark}{schema}{mark}.{mark}{table}{mark}{limit}", columns.join(", ")), engine)
    }

    pub fn sql(&self) -> &str {
        &self.sql
    }
}

/// Whether a SELECT names a column so. In a union the first part gives the names.
fn gives(b: &SetExpr, column: &str) -> bool {
    match b {
        SetExpr::Select(s) => s.projection.iter().any(|item| match item {
            SelectItem::ExprWithAlias { alias, .. } | SelectItem::UnnamedExpr(Expr::Identifier(alias)) => alias.value.eq_ignore_ascii_case(column),
            SelectItem::UnnamedExpr(Expr::CompoundIdentifier(parts)) => parts.last().is_some_and(|p| p.value.eq_ignore_ascii_case(column)),
            _ => false,
        }),
        SetExpr::Query(q) => gives(&q.body, column),
        SetExpr::SetOperation { left, .. } => gives(left, column),
        _ => false,
    }
}

fn no<T>(what: &str) -> Result<T, String> {
    Err(format!("holds {what}, and only one plain SELECT is allowed"))
}

fn unless(odd: bool, what: &str) -> Fit {
    if odd { no(what) } else { Ok(()) }
}

fn each<T>(items: &[T], fit: impl Fn(&T) -> Fit) -> Fit {
    items.iter().try_for_each(fit)
}

fn all<'a>(items: impl IntoIterator<Item = &'a Expr>) -> Fit {
    items.into_iter().try_for_each(expr)
}

fn ident(i: &Ident) -> Fit {
    let odd = i.value.is_empty() || i.value.starts_with('@') || i.value.chars().any(|c| c.is_control() || matches!(c, '"' | '`' | '\'' | '\\'));
    unless(odd, "a name Harbor does not allow")
}

fn names(name: &ObjectName) -> Result<Vec<&str>, String> {
    name.0
        .iter()
        .map(|part| match part {
            ObjectNamePart::Identifier(i) => ident(i).map(|()| i.value.as_str()),
            ObjectNamePart::Function(_) => no("a table name that is worked out"),
        })
        .collect()
}

fn alias(a: &TableAlias) -> Fit {
    ident(&a.name)?;
    unless(a.at.is_some(), "an unusual name for a table")?;
    each(&a.columns, |c| {
        ident(&c.name)?;
        unless(c.data_type.is_some(), "a type beside a name")
    })
}

fn query(q: &Query) -> Fit {
    unless(!q.locks.is_empty(), "a lock on rows")?;
    let odd = q.fetch.is_some() || q.for_clause.is_some() || q.settings.is_some() || q.format_clause.is_some() || !q.pipe_operators.is_empty();
    unless(odd, "an unusual ending")?;
    if let Some(with) = &q.with {
        unless(with.recursive, "WITH RECURSIVE")?;
        each(&with.cte_tables, |c| {
            alias(&c.alias)?;
            unless(c.from.is_some(), "an unusual WITH")?;
            query(&c.query)
        })?;
    }
    if let Some(by) = &q.order_by {
        unless(by.interpolate.is_some(), "an unusual ORDER BY")?;
        match &by.kind {
            OrderByKind::Expressions(by) => each(by, order)?,
            OrderByKind::All(_) => return no("ORDER BY ALL"),
        }
    }
    match &q.limit_clause {
        None => {}
        Some(LimitClause::LimitOffset { limit, offset, limit_by }) => {
            unless(!limit_by.is_empty(), "LIMIT BY")?;
            all(limit.iter().chain(offset.iter().map(|o| &o.value)))?;
        }
        Some(LimitClause::OffsetCommaLimit { offset, limit }) => all([offset, limit])?,
    }
    body(&q.body)
}

fn order(o: &OrderByExpr) -> Fit {
    unless(o.with_fill.is_some(), "an unusual ORDER BY")?;
    expr(&o.expr)
}

fn body(b: &SetExpr) -> Fit {
    match b {
        SetExpr::Select(s) => select(s),
        SetExpr::Query(q) => query(q),
        SetExpr::SetOperation { left, right, .. } => {
            body(left)?;
            body(right)
        }
        SetExpr::Values(_) | SetExpr::Table(_) => no("rows that come from no SELECT"),
        SetExpr::Insert(_) | SetExpr::Update(_) | SetExpr::Delete(_) | SetExpr::Merge(_) => no("something that writes"),
    }
}

fn select(s: &Body) -> Fit {
    unless(s.into.is_some(), "SELECT INTO, which writes")?;
    let odd = !s.optimizer_hints.is_empty()
        || s.select_modifiers.is_some()
        || s.top.is_some()
        || s.exclude.is_some()
        || !s.lateral_views.is_empty()
        || s.prewhere.is_some()
        || !s.connect_by.is_empty()
        || !s.cluster_by.is_empty()
        || !s.distribute_by.is_empty()
        || !s.sort_by.is_empty()
        || !s.named_window.is_empty()
        || s.qualify.is_some()
        || s.value_table_mode.is_some()
        || s.flavor != SelectFlavor::Standard;
    unless(odd, "a part Harbor does not know")?;
    if let Some(Distinct::On(by)) = &s.distinct {
        all(by)?;
    }
    each(&s.projection, |item| match item {
        SelectItem::UnnamedExpr(e) => expr(e),
        SelectItem::ExprWithAlias { expr: e, alias } => {
            ident(alias)?;
            expr(e)
        }
        SelectItem::Wildcard(w) => wildcard(w),
        SelectItem::QualifiedWildcard(..) | SelectItem::ExprWithAliases { .. } => no("an unusual column. Name each column"),
    })?;
    each(&s.from, tables)?;
    all(s.selection.iter().chain(&s.having))?;
    match &s.group_by {
        GroupByExpr::Expressions(by, with) => {
            unless(!with.is_empty(), "an unusual GROUP BY")?;
            all(by)
        }
        GroupByExpr::All(_) => no("GROUP BY ALL"),
    }
}

fn wildcard(w: &WildcardAdditionalOptions) -> Fit {
    let odd = w.opt_ilike.is_some()
        || w.opt_exclude.is_some()
        || w.opt_except.is_some()
        || w.opt_replace.is_some()
        || w.opt_rename.is_some()
        || w.opt_alias.is_some();
    unless(odd, "an unusual *")
}

fn tables(t: &TableWithJoins) -> Fit {
    table(&t.relation)?;
    each(&t.joins, |j| {
        unless(j.global, "a GLOBAL join")?;
        table(&j.relation)?;
        let (JoinOperator::Join(on)
        | JoinOperator::Inner(on)
        | JoinOperator::Left(on)
        | JoinOperator::LeftOuter(on)
        | JoinOperator::Right(on)
        | JoinOperator::RightOuter(on)
        | JoinOperator::FullOuter(on)
        | JoinOperator::CrossJoin(on)) = &j.join_operator
        else {
            return no("an unusual join");
        };
        match on {
            JoinConstraint::On(e) => expr(e),
            JoinConstraint::Using(on) => each(on, |n| names(n).map(drop)),
            JoinConstraint::None => Ok(()),
            JoinConstraint::Natural | JoinConstraint::UsingAlias(..) => no("a join that does not say on what"),
        }
    })
}

fn table(t: &TableFactor) -> Fit {
    match t {
        TableFactor::Table {
            name,
            alias: called,
            args,
            with_hints,
            version,
            with_ordinality,
            partitions,
            json_path,
            sample,
            index_directives,
            inheritance,
        } => {
            unless(args.is_some(), "a function in place of a table")?;
            let odd = !with_hints.is_empty()
                || version.is_some()
                || *with_ordinality
                || !partitions.is_empty()
                || json_path.is_some()
                || sample.is_some()
                || !index_directives.is_empty()
                || inheritance.is_some();
            unless(odd, "an unusual table")?;
            called.iter().try_for_each(alias)?;
            let own = |n: &&str| {
                let n = n.to_lowercase();
                OWN_SCHEMAS.contains(&n.as_str()) || n.starts_with("pg_")
            };
            unless(names(name)?.iter().any(own), "a table that belongs to the database itself")
        }
        TableFactor::Derived { lateral: _, subquery, alias: called, sample } => {
            unless(sample.is_some(), "a sample")?;
            called.iter().try_for_each(alias)?;
            query(subquery)
        }
        TableFactor::NestedJoin { table_with_joins, alias: called } => {
            called.iter().try_for_each(alias)?;
            tables(table_with_joins)
        }
        _ => no("a function in place of a table"),
    }
}

/// Making a value of a type somebody added can run whatever they wrote for it.
fn data_type(t: &DataType) -> Fit {
    let written = t.to_string().to_uppercase();
    let word = written.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default();
    let plain = written.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '(' | ')' | ','));
    unless(!plain || !TYPES.contains(&word), "a type Harbor does not know")
}

fn value(v: &Value) -> Fit {
    match v {
        Value::Number(..) | Value::Boolean(_) | Value::Null => Ok(()),
        // Databases do not agree on what a backslash in a text means.
        Value::SingleQuotedString(s) => unless(s.contains(['\\', '\0']) || s.contains("''"), "a backslash or two quotes in a row in a text"),
        Value::DoubleQuotedString(_) => no("a text in double quotes. Use single quotes"),
        _ => no("a text written in an unusual way"),
    }
}

fn function(f: &Function) -> Fit {
    let [name] = names(&f.name)?[..] else { return no("a function of a schema") };
    let odd = f.uses_odbc_syntax || !matches!(f.parameters, FunctionArguments::None);
    unless(odd, "a function called in an unusual way")?;
    if !FUNCTIONS.contains(&name.to_lowercase().as_str()) {
        return Err(format!("calls {name}, which is not one of the functions a recipe may use"));
    }
    match &f.args {
        FunctionArguments::None => {}
        FunctionArguments::Subquery(q) => query(q)?,
        FunctionArguments::List(list) => {
            each(&list.args, |a| match a {
                FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => expr(e),
                FunctionArg::Unnamed(FunctionArgExpr::Wildcard) => Ok(()),
                _ => no("a function called in an unusual way"),
            })?;
            each(&list.clauses, |c| match c {
                FunctionArgumentClause::OrderBy(by) => each(by, order),
                FunctionArgumentClause::Separator(v) => value(&v.value),
                _ => no("a function called in an unusual way"),
            })?;
        }
    }
    each(&f.within_group, order)?;
    all(f.filter.as_deref())?;
    match &f.over {
        None => Ok(()),
        Some(WindowType::NamedWindow(_)) => no("an unusual window"),
        Some(WindowType::WindowSpec(w)) => {
            unless(w.window_name.is_some(), "an unusual window")?;
            all(&w.partition_by)?;
            each(&w.order_by, order)?;
            let bounds = w.window_frame.iter().flat_map(|f| f.end_bound.iter().chain([&f.start_bound]));
            all(bounds.filter_map(|b| match b {
                WindowFrameBound::Preceding(e) | WindowFrameBound::Following(e) => e.as_deref(),
                WindowFrameBound::CurrentRow => None,
            }))
        }
    }
}

fn operator(op: &BinaryOperator) -> Fit {
    use BinaryOperator::{And, Divide, Eq, Gt, GtEq, Lt, LtEq, Minus, Modulo, Multiply, NotEq, Or, Plus, Spaceship, StringConcat, Xor};
    let known = matches!(op, Plus | Minus | Multiply | Divide | Modulo | StringConcat | Gt | Lt | GtEq | LtEq | Spaceship | Eq | NotEq | And | Or | Xor);
    unless(!known, "an operator Harbor does not know")
}

fn expr(e: &Expr) -> Fit {
    match e {
        Expr::Identifier(i) => ident(i),
        Expr::CompoundIdentifier(parts) => each(parts, ident),
        Expr::IsFalse(e)
        | Expr::IsNotFalse(e)
        | Expr::IsTrue(e)
        | Expr::IsNotTrue(e)
        | Expr::IsNull(e)
        | Expr::IsNotNull(e)
        | Expr::IsUnknown(e)
        | Expr::IsNotUnknown(e)
        | Expr::Nested(e)
        | Expr::Extract { field: _, syntax: _, expr: e }
        | Expr::Ceil { expr: e, .. }
        | Expr::Floor { expr: e, .. } => expr(e),
        Expr::IsDistinctFrom(a, b) | Expr::IsNotDistinctFrom(a, b) | Expr::Position { expr: a, r#in: b } => all([&**a, &**b]),
        Expr::AtTimeZone { timestamp, time_zone } => all([&**timestamp, &**time_zone]),
        Expr::In { expr: e, target, negated: _, global } => {
            unless(*global, "GLOBAL IN")?;
            expr(e)?;
            match target {
                InTarget::List(list) => all(list),
                InTarget::Subquery(q) => query(q),
                _ => no("an unusual IN"),
            }
        }
        Expr::Between { expr: e, negated: _, low, high } => all([&**e, &**low, &**high]),
        Expr::BinaryOp { left, op, right } => {
            operator(op)?;
            all([&**left, &**right])
        }
        Expr::Like { negated: _, any, expr: e, pattern, escape_char } | Expr::ILike { negated: _, any, expr: e, pattern, escape_char } => {
            unless(*any || escape_char.is_some(), "an unusual LIKE")?;
            all([&**e, &**pattern])
        }
        Expr::UnaryOp { op, expr: e } => {
            unless(!matches!(op, UnaryOperator::Plus | UnaryOperator::Minus | UnaryOperator::Not), "an operator Harbor does not know")?;
            expr(e)
        }
        Expr::Cast { kind, expr: e, data_type: t, format } => {
            unless(!matches!(kind, CastKind::Cast | CastKind::DoubleColon) || format.is_some(), "an unusual CAST")?;
            data_type(t)?;
            expr(e)
        }
        Expr::Substring { expr: e, substring_from, substring_for, .. } => {
            all([&**e].into_iter().chain(substring_from.as_deref()).chain(substring_for.as_deref()))
        }
        Expr::Trim { trim_where: _, trim_what, expr: e, trim_characters } => {
            all([&**e].into_iter().chain(trim_what.as_deref()).chain(trim_characters.iter().flatten()))
        }
        Expr::Value(v) => value(&v.value),
        Expr::TypedString(t) => {
            unless(t.uses_odbc_syntax, "a text written in an unusual way")?;
            data_type(&t.data_type)?;
            value(&t.value.value)
        }
        Expr::Interval(i) => expr(&i.value),
        Expr::Function(f) => function(f),
        Expr::Case { operand, conditions, else_result, .. } => {
            all(operand.as_deref().into_iter().chain(else_result.as_deref()))?;
            each(conditions, |c| all([&c.condition, &c.result]))
        }
        Expr::Exists { subquery, .. } | Expr::Subquery(subquery) => query(subquery),
        Expr::Tuple(items) => all(items),
        _ => no("a part Harbor does not know"),
    }
}
