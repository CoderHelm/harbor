//! What a program gets to see of a person whose data is kept and not used. Every answer to an API key passes here, so no
//! list has to think of it: the row stays with its ids and amounts, and the name and the contact details are taken out.
//! Staff who sign in see the person as before, and that the data is restricted.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{Request, State};
use axum::http::{Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use futures_util::StreamExt;
use futures_util::stream::try_unfold;
use harbor_core::format::File;
use serde_json::{Map, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::copy::{ids_in, starts};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

/// What stands where the name or the address was.
pub const INSTEAD: &str = "Restricted";

tokio::task_local! {
    /// Whether an API key has asked for what is answered here.
    static BY_KEY: Arc<AtomicBool>;
}

/// Said where a key is recognized, for whatever is answered to it.
pub(crate) fn a_key_asks() {
    let _ = BY_KEY.try_with(|by| by.store(true, Ordering::Relaxed));
}

/// Stands around every route.
pub async fn from_keys(State(app): State<App>, request: Request, next: Next) -> Response {
    let request = match with_names(&app, request).await {
        Ok(request) => request,
        Err(e) => return e.into_response(),
    };
    let by_key = Arc::new(AtomicBool::new(false));
    let answer = BY_KEY.scope(by_key.clone(), next.run(request)).await;
    if !by_key.load(Ordering::Relaxed) {
        return answer;
    }
    looked_through(&app.pool, answer).await.unwrap_or_else(|e| {
        tracing::error!(error = %format!("{:#}", anyhow::Error::from(e)), "an answer to a key could not be looked through");
        Error::because(503, "busy", "Harbor could not finish this answer. Look at what is there before you send it again.").into_response()
    })
}

/// A place in a list that is sorted by name has the name in it. In what a key gets, whose name it is stands there
/// instead, and before the list is read again the name is put back.
async fn with_names(app: &App, mut request: Request) -> Result<Request> {
    let query = request.uri().query().unwrap_or_default();
    if !request.headers().contains_key("x-api-key") || !PLACES.iter().any(|p| query.contains(p)) {
        return Ok(request);
    }
    let mut parts: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let mut any = false;
    for (field, sent) in parts.iter_mut().filter(|(name, _)| PLACES.contains(&name.as_str())) {
        let Some(mut place) = place(sent).filter(|p| p.to_string().contains(MARK)) else { continue };
        let mut db = app.pool.acquire().await.map_err(Error::no_connection)?;
        let names = names(&mut db).await?;
        if !put_back(&mut place, &names) {
            return Err(Error::invalid(field, "Start from the first page again."));
        }
        *sent = BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&place)?);
        any = true;
    }
    if any {
        let query = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&parts).finish();
        *request.uri_mut() = format!("{}?{query}", request.uri().path()).parse::<Uri>().map_err(anyhow::Error::from)?;
    }
    Ok(request)
}

/// How a list is told where to go on.
const PLACES: [&str; 3] = ["after", "before", "until"];
/// Stands around whose name it is, in a place. No name has it in it.
const MARK: &str = "~#~";

/// A place in a list, when this is one.
fn place(text: &str) -> Option<Value> {
    if text.len() < 16 || !text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(text).ok()?).ok().filter(Value::is_array)
}

/// The names lists are sorted by, for those a key does not get to know: the first, the last, and both.
async fn names(db: &mut PgConnection) -> Result<HashMap<String, [String; 3]>> {
    let of = people(db).await?;
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, lower(first_name), lower(last_name) FROM people.person WHERE id = ANY($1) AND first_name IS NOT NULL AND last_name IS NOT NULL",
    )
    .bind(of)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(id, first, last)| (id.to_string(), [first.clone(), last.clone(), format!("{first} {last}")])).collect())
}

/// Says whether every name could be put back.
fn put_back(place: &mut Value, names: &HashMap<String, [String; 3]>) -> bool {
    match place {
        Value::Array(list) => list.iter_mut().all(|v| put_back(v, names)),
        Value::String(text) if text.contains(MARK) => {
            let mut out = String::new();
            for (at, part) in text.split(MARK).enumerate() {
                if at % 2 == 0 {
                    out.push_str(part);
                    continue;
                }
                let name = part.rsplit_once(':').and_then(|(id, which)| names.get(id)?.get(which.parse::<usize>().ok()?));
                let Some(name) = name else { return false };
                out.push_str(name);
            }
            *text = out;
            true
        }
        _ => true,
    }
}

/// How an answer is written that can be looked through.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Json,
    Table,
    Text,
}

async fn looked_through(pool: &PgPool, answer: Response) -> Result<Response> {
    let kind = answer.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    let form = match kind.split(';').next().unwrap_or_default().trim() {
        json if json.ends_with("json") => Form::Json,
        "text/csv" => Form::Table,
        text if text.starts_with("text/") => Form::Text,
        _ => return Ok(answer),
    };
    let mut db = pool.acquire().await.map_err(Error::no_connection)?;
    let people = people(&mut db).await?;
    if people.is_empty() {
        return Ok(answer);
    }
    let hidden = Hidden::new(&people, words(&mut db, &people).await?);
    let (mut parts, body) = answer.into_parts();
    if form != Form::Json {
        drop(db);
        parts.headers.remove(header::CONTENT_LENGTH);
        let rows = Rows::new(pool.clone(), hidden, form, body);
        return Ok(Response::from_parts(parts, Body::from_stream(try_unfold(rows, Rows::next))));
    }
    // A page of a list, which is never long.
    let bytes = axum::body::to_bytes(body, usize::MAX).await.map_err(anyhow::Error::from)?;
    if bytes.is_empty() {
        return Ok(Response::from_parts(parts, Body::from(bytes)));
    }
    let (mut hidden, mut found) = (hidden, serde_json::from_slice(&bytes)?);
    hidden.beside(&mut db, &found).await?;
    let bytes = if hidden.clean(&mut found) { Bytes::from(serde_json::to_vec(&found)?) } else { bytes };
    parts.headers.remove(header::CONTENT_LENGTH);
    Ok(Response::from_parts(parts, Body::from(bytes)))
}

/// About so much of a file is looked through at a time, so that a long one is never held here as a whole.
const PART: usize = 256 * 1024;

/// A file on its way to a key, a part at a time and each part of whole rows.
struct Rows {
    pool: PgPool,
    hidden: Hidden,
    form: Form,
    body: BodyDataStream,
    /// What came and was not looked at yet.
    chunk: Bytes,
    over: bool,
    held: Held,
    /// The names of the columns, once the first row was there.
    names: Option<Vec<String>>,
}

/// Bytes up to where a row ends.
#[derive(Default)]
struct Held {
    bytes: Vec<u8>,
    looked: usize,
    in_quotes: bool,
    end: usize,
}

impl Held {
    /// A line that ends inside of quotes is not the end of a row.
    fn add(&mut self, more: &[u8], quotes: bool) {
        self.bytes.extend_from_slice(more);
        for (at, b) in self.bytes.iter().enumerate().skip(self.looked) {
            match b {
                b'"' if quotes => self.in_quotes = !self.in_quotes,
                b'\n' if !self.in_quotes => self.end = at + 1,
                _ => {}
            }
        }
        self.looked = self.bytes.len();
    }

    /// The whole rows, or all that is left.
    fn take(&mut self, all: bool) -> Vec<u8> {
        let at = if all { self.bytes.len() } else { self.end };
        let rest = self.bytes.split_off(at);
        self.looked = rest.len();
        self.end = 0;
        std::mem::replace(&mut self.bytes, rest)
    }
}

impl Rows {
    fn new(pool: PgPool, hidden: Hidden, form: Form, body: Body) -> Self {
        Self { pool, hidden, form, body: body.into_data_stream(), chunk: Bytes::new(), over: false, held: Held::default(), names: None }
    }

    async fn next(mut self) -> anyhow::Result<Option<(Bytes, Self)>> {
        loop {
            if self.held.end > 0 || (self.over && !self.held.bytes.is_empty()) {
                let part = self.held.take(self.over && self.chunk.is_empty());
                let part = self.part(part).await.map_err(anyhow::Error::from)?;
                return Ok(Some((part, self)));
            }
            if !self.chunk.is_empty() {
                let more = self.chunk.split_to(PART.min(self.chunk.len()));
                self.held.add(&more, self.form == Form::Table);
            } else if self.over {
                return Ok(None);
            } else if let Some(chunk) = self.body.next().await {
                self.chunk = chunk?;
            } else {
                self.over = true;
            }
        }
    }

    async fn part(&mut self, bytes: Vec<u8>) -> Result<Bytes> {
        let mut found = match self.form {
            Form::Table => table(&bytes, &mut self.names)?,
            _ => Value::String(String::from_utf8_lossy(&bytes).into_owned()),
        };
        if self.hidden.has_others(&found) {
            let mut db = self.pool.acquire().await.map_err(Error::no_connection)?;
            self.hidden.beside(&mut db, &found).await?;
        }
        if !self.hidden.clean(&mut found) {
            return Ok(bytes.into());
        }
        Ok(match found {
            Value::String(text) => text.into_bytes(),
            rows => written(&rows)?,
        }
        .into())
    }
}

/// Everyone whose data is kept and not used, with each record that became one with theirs.
async fn people(db: &mut PgConnection) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar("SELECT DISTINCT unnest(privacy.ids_of(person_id)) FROM privacy.limit_on WHERE what = 'use' AND ended_at IS NULL").fetch_all(db).await
}

/// Whether an API key has asked for what is being answered.
pub(crate) fn asked_by_key() -> bool {
    BY_KEY.try_with(|by| by.load(Ordering::Relaxed)).unwrap_or(false)
}

/// Who a search by name, email or phone may find: everyone for staff, and for a key nobody whose data is kept and not used.
/// It is written before the search itself. By id their rows are still found.
pub(crate) fn findable(person: &str) -> String {
    if asked_by_key() { format!("({person} IS NULL OR {person} NOT IN ({KEPT})) AND ") } else { String::new() }
}

/// The same for a search that is written out: the list of people is without them, and what is called like them, such as a
/// member of staff, is not found by that name or email.
pub(crate) fn findable_in(search: &str) -> String {
    if !asked_by_key() {
        return search.into();
    }
    let but = |column: &str, theirs: &str| format!("CASE WHEN lower({column}) IN ({theirs}) THEN '' ELSE coalesce({column}, '') END");
    let mut sql = search.replace("people.listed ", &format!("(SELECT * FROM people.listed WHERE id NOT IN ({KEPT})) "));
    for of in ["r", "g", "i"] {
        sql = sql.replace(&format!("lower({of}.name) LIKE"), &format!("lower({}) LIKE", but(&format!("{of}.name"), NAMES)));
    }
    sql.replace("lower(r.email) LIKE", &format!("lower({}) LIKE", but("r.email", EMAILS)))
        .replace("u.name || ' ' || u.email", &format!("{} || ' ' || {}", but("u.name", NAMES), but("u.email", EMAILS)))
        .replace("r.contact_name, r.contact_email", &format!("{}, {}", but("r.contact_name", NAMES), but("r.contact_email", EMAILS)))
}

const KEPT: &str = "SELECT person_id FROM privacy.limit_on WHERE what = 'use' AND ended_at IS NULL";
/// What they are called, and their emails.
const NAMES: &str =
    "SELECT lower(n) FROM people.person kept CROSS JOIN unnest(ARRAY[kept.first_name || ' ' || kept.last_name, kept.preferred_name || ' ' || kept.last_name]) n
  WHERE n IS NOT NULL AND kept.id IN (SELECT person_id FROM privacy.limit_on WHERE what = 'use' AND ended_at IS NULL)";
const EMAILS: &str = "SELECT lower(kept.value) FROM people.person_contact kept WHERE kept.kind = 'email' AND kept.value IS NOT NULL
  AND kept.person_id IN (SELECT person_id FROM privacy.limit_on WHERE what = 'use' AND ended_at IS NULL)";

/// What of a person stands in each file of the import format: whose row it is, what is replaced and what is left empty.
const OF_A_PERSON: &[(&str, &str, &[&str], &[&str])] = &[
    ("people", "id", &["first_name", "last_name", "preferred_name"], &["birth_date"]),
    ("contacts", "person_id", &["value", "label", "line1", "line2", "city", "region", "postal_code"], &[]),
    ("households", "primary_person_id", &["name"], &[]),
    ("payment_methods", "payer_person_id", &[], &["token_ref", "payer_ref", "last_four", "expires_on"]),
    ("notes", "person_id", &["body"], &[]),
];
/// Where a name can stand in what staff typed.
const TYPED: &[(&str, &str)] = &[
    ("freezes", "reason"),
    ("price_changes", "reason"),
    ("invoices", "description"),
    ("notes", "body"),
    ("households", "name"),
    ("coaches", "name"),
    ("class_sessions", "cancel_reason"),
];
/// The file that says which rows were kept back.
pub(crate) const KEPT_BACK: &str = "kept_back.csv";

/// Goes over the rows of a file in the import format that is written for a key.
pub(crate) struct ForKey {
    hidden: Hidden,
    pub people: Vec<Uuid>,
    kept: Vec<(String, String)>,
}

impl ForKey {
    /// Nothing when nobody's data is restricted.
    pub async fn read(db: &mut PgConnection) -> Result<Option<Self>> {
        let people = people(&mut *db).await?;
        if people.is_empty() {
            return Ok(None);
        }
        let hidden = Hidden::new(&people, words(db, &people).await?);
        Ok(Some(Self { hidden, people, kept: Vec::new() }))
    }

    /// Takes them out of a row, and says whether anything was taken. `get` gives what a column refers to in Harbor.
    pub fn clean(&self, file: &File, row: &mut [String], get: impl Fn(&str) -> String) -> bool {
        let of = OF_A_PERSON.iter().find(|f| f.0 == file.name).filter(|f| self.hidden.people.contains(&get(f.1)));
        let mut any = of.is_some();
        for (column, cell) in file.columns.iter().zip(row) {
            if of.is_some_and(|f| f.2.contains(&column.name)) && !cell.is_empty() {
                *cell = INSTEAD.into();
            } else if of.is_some_and(|f| f.3.contains(&column.name)) {
                cell.clear();
            } else if TYPED.contains(&(file.name, column.name)) {
                any |= self.hidden.text(cell, &[]);
            }
        }
        any
    }

    pub fn keep_back(&mut self, file: &str, id: &str) {
        self.kept.push((file.into(), id.into()));
    }

    /// The list of those rows.
    pub fn list(&self) -> Result<Vec<u8>> {
        let mut out = csv::Writer::from_writer(Vec::new());
        out.write_record(["file", "id"]).map_err(anyhow::Error::from)?;
        for (file, id) in &self.kept {
            out.write_record([file, id]).map_err(anyhow::Error::from)?;
        }
        Ok(out.into_inner().map_err(|e| anyhow::anyhow!("{e}"))?)
    }
}

/// Whoever teaches here can be a member too, and is known by the email of both. A key gets no photo of them while their data is restricted.
pub(crate) async fn teaches(db: &mut PgConnection, caller: &Caller, instructor: Uuid) -> Result<()> {
    if !matches!(caller, Caller::Key { .. }) {
        return Ok(());
    }
    let restricted: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bookings.instructor i JOIN platform.staff_user u ON u.id = i.staff_user_id
           JOIN people.person_contact c ON c.kind = 'email' AND lower(c.value) = lower(u.email) WHERE i.id = $1 AND c.person_id = ANY($2))",
    )
    .bind(instructor)
    .bind(people(&mut *db).await?)
    .fetch_one(db)
    .await?;
    if restricted { Err(Error::not_found("photo")) } else { Ok(()) }
}

/// A copy of everything goes to a key only when those whose data is restricted now were kept out of it when it was written.
pub(crate) async fn may_have(db: &mut PgConnection, caller: &Caller, kept_out: &[Uuid]) -> Result<()> {
    if matches!(caller, Caller::Key { .. }) && !people(db).await?.iter().all(|id| kept_out.contains(id)) {
        return Err(Error::because(409, "restricted", "This copy has the details of a person whose data is restricted. Start a new one with this key."));
    }
    Ok(())
}

/// Stands between the number of a column and its name, as two columns can have one name.
const COLUMN: char = '\u{1f}';

/// The rows of a file, each with its columns by number and name. The first one of all is the names.
fn table(bytes: &[u8], names: &mut Option<Vec<String>>) -> Result<Value> {
    let mut rows = Vec::new();
    for row in csv::ReaderBuilder::new().has_headers(false).flexible(true).from_reader(bytes).records() {
        let row = row.map_err(anyhow::Error::from)?;
        let names = names.get_or_insert_with(|| row.iter().map(|n| n.trim_start_matches('\u{feff}').to_string()).collect());
        let cell = |(at, cell): (usize, &str)| (format!("{at:05}{COLUMN}{}", names.get(at).map_or("", String::as_str)), Value::from(cell));
        rows.push(Value::Object(row.iter().enumerate().map(cell).collect()));
    }
    Ok(Value::Array(rows))
}

fn written(rows: &Value) -> Result<Vec<u8>> {
    let mut out = csv::WriterBuilder::new().flexible(true).from_writer(Vec::new());
    for row in rows.as_array().into_iter().flatten().filter_map(Value::as_object) {
        let mut cells: Vec<(&String, &str)> = row.iter().map(|(at, cell)| (at, cell.as_str().unwrap_or_default())).collect();
        cells.sort();
        out.write_record(cells.iter().map(|c| c.1)).map_err(anyhow::Error::from)?;
    }
    Ok(out.into_inner().map_err(|e| anyhow::anyhow!("{e}"))?)
}

/// The names and contact details of a person: whose, the first, last and preferred name when it is a name, and as it is written.
type Word = (Uuid, Option<Vec<String>>, String);

async fn words(db: &mut PgConnection, of: &[Uuid]) -> sqlx::Result<Vec<Word>> {
    sqlx::query_as(
        "SELECT person, single, word FROM (
           SELECT id AS person, ARRAY[lower(btrim(first_name)), lower(btrim(last_name)), lower(btrim(coalesce(preferred_name, '')))] AS single,
             unnest(ARRAY[first_name || ' ' || last_name, last_name || ' ' || first_name, last_name || ', ' || first_name, preferred_name || ' ' || last_name, last_name || ', ' || preferred_name]) AS word
             FROM people.person WHERE id = ANY($1)
           UNION ALL SELECT person_id, NULL, unnest(ARRAY[value, line1, concat_ws(E'\\n', line1, line2, nullif(concat_ws(' ', city, region, postal_code), '')), concat_ws(', ', line1, line2)])
             FROM people.person_contact WHERE person_id = ANY($1)
           -- as they were when a bill was written or a paper was signed
           UNION ALL SELECT a.person_id, NULL, unnest(ARRAY[i.bill_to ->> 'name', i.bill_to ->> 'address']) FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = ANY($1)
           UNION ALL SELECT person_id, NULL, address FROM messages.message WHERE person_id = ANY($1)
           UNION ALL SELECT signer_person_id, NULL, signed_name FROM documents.document WHERE person_id = ANY($1) AND signer_person_id = ANY($1)
           UNION ALL SELECT person_id, NULL, unnest(ARRAY[name, email]) FROM people.company_employee WHERE person_id = ANY($1)) w
         -- a short number is a door, and just as well an amount
         WHERE length(btrim(word)) >= 3 AND (word ~ '[^0-9 ]' OR length(word) >= 7) GROUP BY person, single, word",
    )
    .bind(of)
    .fetch_all(db)
    .await
}

#[derive(Default)]
struct Hidden {
    people: HashSet<String>,
    /// All of them in small letters, and by what each begins with, the longest first.
    all: HashSet<String>,
    words: HashMap<String, Vec<String>>,
    /// First, last and preferred name of each of them.
    singles: HashMap<String, Vec<String>>,
    /// What other people in this answer are called.
    others: HashMap<String, HashSet<String>>,
}

impl Hidden {
    fn new(people: &[Uuid], words: Vec<Word>) -> Self {
        let mut it = Self { people: people.iter().map(Uuid::to_string).collect(), ..Self::default() };
        for (person, singles, word) in words {
            if let Some(singles) = singles {
                it.singles.insert(person.to_string(), singles);
            }
            it.all.insert(word.trim().to_lowercase());
        }
        for word in &it.all {
            it.words.entry(beginning(word)).or_default().push(word.clone());
        }
        it.words.values_mut().for_each(|w| w.sort_by_key(|w| std::cmp::Reverse(w.len())));
        it
    }

    /// Whether anybody else could be named in this.
    fn has_others(&self, found: &Value) -> bool {
        let mut there = Default::default();
        ids_in(found, &mut there);
        there.iter().any(|id| !self.people.contains(&id.to_string()))
    }

    /// Whoever has the same name or lives at the same address keeps theirs, in rows that say who they are.
    async fn beside(&mut self, db: &mut PgConnection, found: &Value) -> sqlx::Result<()> {
        let mut there = Default::default();
        ids_in(found, &mut there);
        let others: Vec<Uuid> = there.into_iter().filter(|id| !self.people.contains(&id.to_string())).collect();
        self.others.clear();
        if !others.is_empty() {
            self.also(words(db, &others).await?);
        }
        Ok(())
    }

    fn also(&mut self, words: Vec<Word>) {
        for (person, _, word) in words {
            self.others.entry(person.to_string()).or_default().insert(word.trim().to_lowercase());
        }
    }

    /// Says whether anything was taken out.
    fn clean(&self, value: &mut Value) -> bool {
        self.within(value, &[])
    }

    /// `near` is whom the closest object around it names.
    fn within(&self, value: &mut Value, near: &[String]) -> bool {
        match value {
            Value::String(text) => match place(text) {
                Some(mut at) => {
                    let any = self.place(&mut at);
                    if any {
                        *text = BASE64_URL_SAFE_NO_PAD.encode(at.to_string());
                    }
                    any
                }
                // An id is no name, also when a number is in it.
                None => Uuid::parse_str(text).is_err() && self.text(text, near),
            },
            Value::Array(list) => list.iter_mut().fold(false, |any, v| self.within(v, near) | any),
            Value::Object(map) => self.object(map, near),
            _ => false,
        }
    }

    /// Writes whose name it is into a place in a list, for the name.
    fn place(&self, at: &mut Value) -> bool {
        match at {
            Value::Array(list) => list.iter_mut().fold(false, |any, v| self.place(v) | any),
            Value::String(text) => self.singles.iter().any(|(id, names)| {
                let [first, last, _] = &names[..] else { return false };
                if text.is_empty() {
                    return false;
                }
                let whole = format!("{first} {last}");
                for (which, name) in [first, last].into_iter().enumerate() {
                    if text.trim() == name.as_str() {
                        *text = format!("{MARK}{id}:{which}{MARK}");
                        return true;
                    }
                }
                replace(text, &format!("{MARK}{id}:2{MARK}"), |rest| starts(rest, &whole))
            }),
            _ => false,
        }
    }

    /// Whether this belongs to somebody else in this row, and to none of them.
    fn is_anothers(&self, word: &str, near: &[String]) -> bool {
        !near.iter().any(|id| self.people.contains(id)) && near.iter().any(|id| self.others.get(id).is_some_and(|w| w.contains(word)))
    }

    fn object(&self, map: &mut Map<String, Value>, around: &[String]) -> bool {
        // Whoever stands in a part of the row, such as its person, is in the row too.
        let own: Vec<String> = map
            .values()
            .flat_map(|v| match v {
                Value::Array(list) => list.iter().collect(),
                Value::Object(part) => part.values().collect(),
                one => vec![one],
            })
            .filter_map(Value::as_str)
            .filter(|id| self.people.contains(*id) || self.others.contains_key(*id))
            .map(String::from)
            .collect();
        let near = if own.is_empty() { around } else { &own[..] };
        let mut any = self.names(map, near);
        // Beside the bar of a long list stands what the row there is sorted by, and not whose row it is.
        if map.contains_key("position")
            && map.contains_key("after")
            && let Some(value) = map.get_mut("value")
            && value.as_str().map(str::to_lowercase).is_some_and(|v| self.singles.values().flatten().any(|s| *s == v))
        {
            any |= taken(value);
        }
        // A town says little by itself, and much beside the rest of an address that was taken out.
        let street = map.iter().find(|(k, _)| called(k) == "line1").and_then(|(_, v)| v.as_str()).map(str::to_lowercase);
        if street.is_some_and(|s| self.all.contains(s.trim()) && !self.is_anothers(s.trim(), near)) {
            for (_, v) in map.iter_mut().filter(|(k, _)| ["line1", "line2", "city", "region", "postal_code"].contains(&called(k))) {
                any |= taken(v);
            }
        }
        map.values_mut().fold(any, |any, v| self.within(v, near) | any)
    }

    /// Names that stand in parts, each in a field of its own.
    fn names(&self, map: &mut Map<String, Value>, near: &[String]) -> bool {
        let part = |name: &str| map.iter().find(|(k, _)| called(k) == name).and_then(|(_, v)| v.as_str()).map(|v| v.trim().to_lowercase()).unwrap_or_default();
        let (first, last, preferred) = (part("first_name"), part("last_name"), part("preferred_name"));
        let mut whole = [&first, &preferred].into_iter().filter(|f| !f.is_empty() && !last.is_empty()).map(|f| format!("{f} {last}"));
        let is_one = whole.any(|w| self.all.contains(&w) && !self.is_anothers(&w, near));
        // The row says that it is one of them. Then a part of the name alone is theirs as well.
        let theirs: Vec<&String> = near.iter().filter_map(|id| self.singles.get(id)).flatten().filter(|s| !s.is_empty()).collect();
        // It names nobody else, so what they were called before is theirs too.
        let only = !near.is_empty() && near.iter().all(|id| self.people.contains(id));
        let mut any = false;
        for (key, value) in map.iter_mut() {
            let key = called(key);
            let Some(text) = value.as_str().map(|v| v.trim().to_lowercase()) else { continue };
            let is_part = ["first_name", "last_name", "preferred_name"].contains(&key);
            if is_part && (is_one || only) || (is_part || names_a_person(key)) && theirs.iter().any(|s| **s == text) {
                any |= taken(value);
            } else if ["subject", "preview", "body", "html", "text"].contains(&key)
                && let Value::String(text) = value
            {
                // How a message greets them.
                for name in &theirs {
                    any |= replace(text, INSTEAD, |rest| starts(rest, name));
                }
            }
        }
        any
    }

    fn text(&self, text: &mut String, near: &[String]) -> bool {
        replace(text, INSTEAD, |rest| {
            let words = self.words.get(&beginning(rest))?;
            words.iter().filter(|w| !self.is_anothers(w, near)).find_map(|w| starts(rest, w).filter(|len| !cut(rest, *len)))
        })
    }
}

/// The first letters and digits of a text in small letters, or the first sign when it begins with none.
fn beginning(text: &str) -> String {
    let word: String = text.chars().take_while(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    if word.is_empty() { text.chars().take(1).collect() } else { word }
}

/// The name of a field, also of a column of a file.
fn called(key: &str) -> &str {
    key.rsplit(COLUMN).next().unwrap_or(key)
}

fn names_a_person(key: &str) -> bool {
    ["name", "person", "payer", "holder", "member", "buyer", "player"].contains(&key)
}

/// Takes a text out. An empty one stays as it is.
fn taken(value: &mut Value) -> bool {
    match value {
        Value::String(text) if !text.trim().is_empty() && text.as_str() != INSTEAD => {
            *text = INSTEAD.into();
            true
        }
        _ => false,
    }
}

/// Puts `with` where `found` finds something at the start of a word and says how many bytes it takes. Only whole words,
/// so that Ann Lee stays in Joann Leeds.
fn replace(text: &mut String, with: &str, found: impl Fn(&str) -> Option<usize>) -> bool {
    let (mut out, mut any, mut rest, mut before) = (String::new(), false, text.as_str(), None::<char>);
    while let Some(c) = rest.chars().next() {
        let begins = !(before.is_some_and(char::is_alphanumeric) && c.is_alphanumeric());
        if begins && let Some(len) = found(rest).filter(|len| *len > 0 && !cut(rest, *len)) {
            out.push_str(with);
            any = true;
            before = rest[..len].chars().next_back();
            rest = &rest[len..];
            continue;
        }
        out.push(c);
        before = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    if any {
        *text = out;
    }
    any
}

/// Whether a word would be cut in two there.
fn cut(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(char::is_alphanumeric) && text[at..].chars().next().is_some_and(char::is_alphanumeric)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    const ADA: u128 = 1;
    /// Somebody else who is called Ada Moss too.
    const TWIN: u128 = 2;
    const LEO: u128 = 3;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn hidden() -> Hidden {
        let name =
            |n, first: &str, last: &str| -> Word { (id(n), Some(vec![first.to_lowercase(), last.to_lowercase(), String::new()]), format!("{first} {last}")) };
        let contact = |n, value: &str| -> Word { (id(n), None, value.into()) };
        let mut it = Hidden::new(
            &[id(ADA)],
            vec![
                name(ADA, "Ada", "Moss"),
                contact(ADA, "Moss, Ada"),
                contact(ADA, "ada@example.com"),
                contact(ADA, "+1 555 0100"),
                contact(ADA, "7 Quince Row"),
            ],
        );
        it.also(vec![name(TWIN, "Ada", "Moss"), name(LEO, "Leo", "Moss"), contact(LEO, "7 Quince Row")]);
        it
    }

    fn cleaned(mut v: Value) -> Value {
        hidden().clean(&mut v);
        v
    }

    #[test]
    fn a_row_keeps_its_ids_and_amounts_and_loses_the_name() {
        let row = json!({ "rows": [{ "person_id": id(ADA), "payer": "Ada Moss", "total_minor": 12_900, "note": "For ADA MOSS, ada@example.com" }] });
        let is = json!({ "rows": [{ "person_id": id(ADA), "payer": INSTEAD, "total_minor": 12_900, "note": "For Restricted, Restricted" }] });
        assert_eq!(cleaned(row), is);
        assert_eq!(
            cleaned(json!(["Moss, Ada", "call +1 555 0100", "Ada Mossberg", "Nada Moss"])),
            json!([INSTEAD, "call Restricted", "Ada Mossberg", "Nada Moss"])
        );
    }

    #[test]
    fn a_name_in_parts_goes_too() {
        let row = cleaned(json!({ "first_name": "Ada", "last_name": "Moss", "state": "active" }));
        assert_eq!(row, json!({ "first_name": INSTEAD, "last_name": INSTEAD, "state": "active" }));
        let row = cleaned(json!({ "person": { "id": id(ADA), "name": "Ada" }, "text": "Ada, see you" }));
        assert_eq!(row, json!({ "person": { "id": id(ADA), "name": INSTEAD }, "text": "Restricted, see you" }));
        let change = json!({ "subject_id": id(ADA), "before": { "last_name": "Fern" }, "after": { "last_name": "Moss" } });
        assert_eq!(cleaned(change)["before"], json!({ "last_name": INSTEAD }), "what they were called before");
        assert_eq!(cleaned(json!({ "person_id": id(ADA), "text": "Hi Ada, see you" }))["text"], "Hi Restricted, see you");
        let home = cleaned(json!({ "id": id(ADA), "contacts": [{ "line1": "7 Quince Row", "city": "Tidewater", "country": "US" }] }));
        assert_eq!(home["contacts"], json!([{ "line1": INSTEAD, "city": INSTEAD, "country": "US" }]));
    }

    #[test]
    fn whoever_has_the_same_name_or_address_keeps_it() {
        let twin = json!({ "person_id": id(TWIN), "first_name": "Ada", "last_name": "Moss", "payer": "Ada Moss" });
        assert_eq!(cleaned(twin.clone()), twin);
        let leo = json!({ "person_id": id(LEO), "name": "Leo Moss", "home": { "line1": "7 Quince Row", "city": "Tidewater" } });
        assert_eq!(cleaned(leo.clone()), leo);
        // The row is about Leo, and the name in it is hers.
        assert_eq!(cleaned(json!({ "person_id": id(LEO), "name": "Leo Moss", "payer": "Ada Moss" }))["payer"], INSTEAD);
        assert_eq!(cleaned(json!({ "person_id": id(TWIN), "payer_id": id(ADA), "payer": "Ada Moss" }))["payer"], INSTEAD, "one of them is in the row");
    }

    #[test]
    fn a_file_keeps_its_rows_and_columns() {
        let file = "number,name,name,first_name,last_name,amount\n1,Ada Moss,\"a, b\",Ada,Moss,12.90\n2,Leo Moss,c,Leo,Moss,1.00\n";
        let mut rows = table(file.as_bytes(), &mut None).unwrap();
        assert_eq!(String::from_utf8(written(&rows).unwrap()).unwrap(), file);
        assert!(hidden().clean(&mut rows));
        let is = "number,name,name,first_name,last_name,amount\n1,Restricted,\"a, b\",Restricted,Restricted,12.90\n2,Leo Moss,c,Leo,Moss,1.00\n";
        assert_eq!(String::from_utf8(written(&rows).unwrap()).unwrap(), is);
    }

    #[test]
    fn a_place_in_a_list_has_no_name_in_it_and_still_works() {
        let names = HashMap::from([(id(ADA).to_string(), ["ada".to_string(), "moss".into(), "ada moss".into()])]);
        for keys in [json!(["print", ["moss", "ada"], id(LEO)]), json!(["2030-01-07 ada moss", id(LEO)]), json!(["print", ["fern", "leo"], id(LEO)])] {
            let sent = BASE64_URL_SAFE_NO_PAD.encode(keys.to_string());
            let page = cleaned(json!({ "next": sent }));
            let mut at = place(page["next"].as_str().unwrap()).unwrap();
            assert!(!at.to_string().contains("moss") && !at.to_string().contains("ada"), "{at}");
            assert!(put_back(&mut at, &names));
            assert_eq!(at, keys);
        }
        let mut of_another = json!([format!("{MARK}{}:1{MARK}", id(LEO))]);
        assert!(!put_back(&mut of_another, &names), "nobody else is named that way");
        assert_eq!(cleaned(json!({ "position": 4, "value": "moss", "after": null }))["value"], INSTEAD);
    }

    #[test]
    fn a_long_file_is_cut_where_rows_end() {
        let file = "a,b\n1,\"two\nlines, \"\"so\"\"\"\n2,x\n3,no end";
        for size in 1..file.len() {
            let (mut held, mut parts) = (Held::default(), Vec::new());
            for more in file.as_bytes().chunks(size) {
                held.add(more, true);
                if held.end > 0 {
                    parts.push(String::from_utf8(held.take(false)).unwrap());
                }
            }
            parts.push(String::from_utf8(held.take(true)).unwrap());
            assert_eq!(parts.concat(), file);
            let mut names = None;
            let rows: usize = parts.iter().map(|p| table(p.as_bytes(), &mut names).unwrap().as_array().unwrap().len()).sum();
            assert_eq!(rows, 4, "{parts:?}");
        }
    }

    #[tokio::test]
    async fn a_long_file_goes_on_before_its_end_is_there() {
        let pool = PgPool::connect_lazy("postgres://127.0.0.1:1/none").unwrap();
        let file = format!("number,payer\n{}", "1,Ada Moss\n".repeat(PART / 4));
        let sent = futures_util::stream::iter([Ok::<_, std::io::Error>(file.clone())]).chain(futures_util::stream::pending());
        let rows = Rows::new(pool, hidden(), Form::Table, Body::from_stream(sent));
        let (first, rows) = rows.next().await.unwrap().unwrap();
        assert!(first.starts_with(b"number,payer\n1,Restricted\n") && !String::from_utf8_lossy(&first).contains("Moss"));
        assert!(first.len() < 2 * PART && rows.chunk.len() >= file.len() - PART, "only as much is looked at as goes on");
        let (next, _) = rows.next().await.unwrap().unwrap();
        assert!(next.starts_with(b"1,Restricted\n"), "the names of the columns count for the later parts too");
    }

    /// A new column with words in it is not written for a key before somebody looked at it.
    #[test]
    fn each_column_of_the_format_was_looked_at() {
        use harbor_core::format::{FILES, Kind};
        const NOT_OF_A_PERSON: &[&str] = &[
            "clubs name",
            "people category",
            "old_ids system",
            "old_ids value",
            "plans name",
            "plans description",
            "memberships payment_method_id",
            "payment_methods provider",
            "payment_methods label",
            "payment_methods merchant_account",
            "invoices number",
            "payments payment_method_id",
            "payments provider",
            "payments payment_ref",
            "payments merchant_account",
            "notes author",
            "class_types name",
            "class_types description",
            "rooms name",
            "class_series at_time",
        ];
        let mut new = Vec::new();
        for file in FILES {
            for c in file.columns.iter().filter(|c| matches!(c.kind, Kind::Text(_)) && c.name != "id") {
                let of = OF_A_PERSON.iter().any(|f| f.0 == file.name && (f.2.contains(&c.name) || f.3.contains(&c.name)));
                let name = format!("{} {}", file.name, c.name);
                if !of && !TYPED.contains(&(file.name, c.name)) && !NOT_OF_A_PERSON.contains(&name.as_str()) {
                    new.push(name);
                }
            }
        }
        assert!(new.is_empty(), "say in OF_A_PERSON, TYPED or here what these are: {new:?}");
    }

    #[test]
    fn an_answer_without_them_is_left_alone() {
        assert!(!hidden().clean(&mut json!({ "name": "Leo Moss", "person_id": id(LEO), "rows": [1, null, true] })));
    }
}
