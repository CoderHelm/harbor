//! Reads another system's database with a recipe, and writes what it finds as files in the import format.
//! It only ever reads there, and it knows nothing of Harbor's own database.

pub mod bring;
pub mod carry;
mod look;
mod mysql;
pub mod outside;
mod postgres;

use std::fmt;
use std::fs::File;
use std::io::{self, BufWriter};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use harbor_core::bring::RECIPE_FILE;
use harbor_core::connect::{Check, Engine, Pull, Recipe, Select, Shape, exact, moment};
use harbor_core::format::{MANIFEST, manifest};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use tokio::net::TcpStream;

/// How long a database may take to answer the first call.
const REACH: Duration = Duration::from_secs(15);
/// How long one SELECT may take.
const ANSWER: Duration = Duration::from_secs(30 * 60);
/// How often a read starts again because the data was refreshed in the middle of it.
const TRIES: usize = 3;

/// Never shown, not even by mistake in a log.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(text)
    }
    pub(crate) fn open(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(hidden)")
    }
}

/// Where a database is and who reads it.
#[derive(Debug, Clone)]
pub struct Connection {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: Secret,
    /// Certificates to trust besides the public ones, as PEM.
    pub trust: Option<Vec<u8>>,
    /// Refuse an address inside a private network.
    pub public_only: bool,
}

/// Why a read stopped. Each says what to do about it, and none holds the password.
#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error("There is no server called {0}. Check the address for a typing mistake.")]
    NoSuchHost(String),
    #[error("{0} is inside a private network, and Harbor cannot get there from here. Run harbor bring on a computer in that network instead.")]
    Private(String),
    #[error("{0} did not answer within {secs} seconds. Its owner has to let the address you connect from through their firewall.", secs = REACH.as_secs())]
    NoAnswer(String),
    #[error("{0} refused the connection. Check the port number, and ask its owner whether outside connections are allowed.")]
    Refused(String),
    #[error("{0} does not offer an encrypted connection. Harbor never sends a password without one.")]
    NotEncrypted(String),
    #[error("The certificate of {host} could not be trusted, so nothing was sent. {why}")]
    Certificate { host: String, why: String },
    #[error("The file with certificates to trust could not be read. It should hold certificates in PEM form.")]
    TrustFile,
    #[error("The name or the password is wrong.")]
    Password,
    #[error("The database does not let {0} in from this address. Its owner has to allow it.")]
    NotLetIn(String),
    #[error("There is no database called {0} on that server.")]
    NoSuchDatabase(String),
    #[error("The database asks for a way to sign in that Harbor does not know. Ask its owner for a reader with a plain password.")]
    SignIn,
    #[error("{at}: the reader has no right to read this. Its owner has to allow it. The database said: {said}")]
    NoRight { at: String, said: String },
    #[error("{at}: a table or a column in the recipe is not there any more, so nothing was taken. The database said: {said}")]
    Lost { at: String, said: String },
    #[error("{at}: the database could not answer. It said: {said}")]
    Said { at: String, said: String },
    #[error("{at}: the connection broke off. Nothing was taken from this read.")]
    Broke { at: String },
    #[error("{at}: {why}. Nothing was taken from this read.")]
    Shape { at: String, why: String },
    #[error("The data there is from {}, which is more than {most} minutes ago. Nothing was taken. Ask its owner why it is not refreshed.", .at.format("%Y-%m-%d %H:%M UTC"))]
    Late { at: DateTime<Utc>, most: i64 },
    #[error("The data there did not say when it was refreshed. Nothing was taken.")]
    NoTime,
    #[error("The data was refreshed again and again while Harbor read it. Nothing was taken. Try at a quieter time.")]
    Moving,
    #[error("{file}: {read} were read, and the check in the recipe says {told}. Nothing was taken.")]
    Check { file: String, read: String, told: String },
    #[error("Harbor could not write to its working folder: {0}")]
    Folder(#[from] io::Error),
}

type Result<T, E = Failure> = std::result::Result<T, E>;

/// Takes an answer row by row, so a table never has to fit in memory.
trait Take: Send {
    fn headings(&mut self, names: &[String]) -> Result<()>;
    fn row(&mut self, cells: &[Option<&str>]) -> Result<()>;
}

/// An open connection. Everything between `begin` and `end` sees one moment, where the engine can do that.
enum Source {
    Postgres(postgres::Source),
    Mysql(mysql::Source),
}

impl Source {
    async fn open(engine: Engine, to: &Connection) -> Result<Self> {
        match engine {
            Engine::Postgres => Ok(Self::Postgres(postgres::Source::open(to).await?)),
            Engine::Mysql => Ok(Self::Mysql(mysql::Source::open(to).await?)),
        }
    }
    async fn begin(&mut self) -> Result<()> {
        match self {
            Self::Postgres(s) => s.begin().await,
            Self::Mysql(s) => s.begin().await,
        }
    }
    async fn end(&mut self) -> Result<()> {
        match self {
            Self::Postgres(s) => s.end().await,
            Self::Mysql(s) => s.end().await,
        }
    }
    async fn read(&mut self, at: &str, select: &Select, take: &mut dyn Take) -> Result<()> {
        match self {
            Self::Postgres(s) => s.read(at, select.sql(), take).await,
            Self::Mysql(s) => s.read(at, select.sql(), take).await,
        }
    }

    /// The columns of every table the reader may see. Written here, and never by a recipe.
    async fn columns(&mut self, take: &mut dyn Take) -> Result<()> {
        const COLUMNS: &str = "SELECT table_schema, table_name, column_name, data_type FROM information_schema.columns
            WHERE table_schema NOT IN ('information_schema', 'pg_catalog', 'pg_internal', 'mysql', 'performance_schema', 'sys')
            ORDER BY table_schema, table_name, ordinal_position";
        match self {
            Self::Postgres(s) => s.read("the list of tables", COLUMNS, take).await,
            Self::Mysql(s) => s.read("the list of tables", COLUMNS, take).await,
        }
    }

    async fn may_write(&mut self) -> Result<Option<String>> {
        let at = "the rights of the reader";
        let mut one = One { at, columns: 0, rows: 0, value: None };
        match self {
            Self::Postgres(s) => s.read(at, postgres::Source::MAY_WRITE, &mut one).await?,
            Self::Mysql(s) => s.read(at, mysql::Source::MAY_WRITE, &mut one).await?,
        }
        Ok(one.value)
    }

    /// The only value of an answer with one row and one column.
    async fn one(&mut self, at: &str, select: &Select) -> Result<Option<String>> {
        let mut one = One { at, columns: 0, rows: 0, value: None };
        self.read(at, select, &mut one).await?;
        if one.columns != 1 || one.rows != 1 {
            return Err(Failure::Shape { at: at.into(), why: "the SELECT should give one row with one value".into() });
        }
        Ok(one.value)
    }
}

struct One<'a> {
    at: &'a str,
    columns: usize,
    rows: usize,
    value: Option<String>,
}

impl Take for One<'_> {
    fn headings(&mut self, names: &[String]) -> Result<()> {
        self.columns = names.len();
        Ok(())
    }
    fn row(&mut self, cells: &[Option<&str>]) -> Result<()> {
        self.rows += 1;
        if self.rows > 1 {
            return Err(Failure::Shape { at: self.at.into(), why: "the SELECT should give one row with one value".into() });
        }
        self.value = cells.first().copied().flatten().map(Into::into);
        Ok(())
    }
}

/// Writes one file while its rows arrive.
struct Writing<'a> {
    at: &'a str,
    pull: &'a Pull,
    shape: Option<Shape<'a>>,
    csv: csv::Writer<BufWriter<File>>,
}

impl Writing<'_> {
    fn wrong(&self, why: String) -> Failure {
        Failure::Shape { at: self.at.into(), why }
    }
}

fn written(e: csv::Error) -> Failure {
    Failure::Folder(e.into())
}

impl Take for Writing<'_> {
    fn headings(&mut self, names: &[String]) -> Result<()> {
        let shape = Shape::new(self.pull, names).map_err(|why| self.wrong(why))?;
        self.csv.write_record(shape.header()).map_err(written)?;
        self.shape = Some(shape);
        Ok(())
    }
    fn row(&mut self, cells: &[Option<&str>]) -> Result<()> {
        let Some(shape) = &mut self.shape else { return Err(self.wrong("the answer had no headings".into())) };
        let row = shape.row(cells).map_err(|why| self.wrong(why))?;
        self.csv.write_record(row).map_err(written)
    }
}

/// What was read, and from which moment.
#[derive(Debug)]
pub struct Taken {
    pub at: DateTime<Utc>,
    /// The source said so itself. Otherwise it is when the read began, and the data may be older.
    pub refreshed: bool,
    pub whole: bool,
    /// The rows of each file, in the order they are loaded.
    pub rows: Vec<(String, u64)>,
}

/// What Harbor wants to know this time.
#[derive(Debug, Clone, Copy)]
pub enum Ask {
    Everything,
    /// Only what changed since the data Harbor has.
    Since(DateTime<Utc>),
}

pub struct Reader {
    source: Source,
}

impl Reader {
    pub async fn open(engine: Engine, to: &Connection) -> Result<Self> {
        Ok(Self { source: Source::open(engine, to).await? })
    }

    /// Whether the user could change data there. None when the server does not say. Harbor only reads either way.
    pub async fn may_write(&mut self) -> Result<Option<bool>> {
        self.source.begin().await?;
        let told = self.source.may_write().await;
        self.source.end().await?;
        match told {
            Ok(count) => Ok(count.and_then(|c| c.trim().parse::<u64>().ok()).map(|c| c > 0)),
            Err(Failure::Said { .. } | Failure::NoRight { .. } | Failure::Lost { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Writes one file for each SELECT of the recipe into an empty folder. Nothing at all when the data
    /// there is no newer than `have`.
    pub async fn read(&mut self, recipe: &Recipe, ask: Ask, have: Option<DateTime<Utc>>, folder: &Path) -> Result<Option<Taken>> {
        // What a club or a plan is can be seen only in all rows of a table that is matched later.
        let ready = recipe.files.iter().all(|f| f.spec.is_some());
        let ask = if ready { ask } else { Ask::Everything };
        for _ in 0..TRIES {
            self.source.begin().await?;
            let before = self.fresh(recipe).await?;
            let at = before.unwrap_or_else(Utc::now);
            if have.is_some_and(|have| at <= have) {
                self.source.end().await?;
                return Ok(None);
            }
            let mut taken = Taken { at, refreshed: before.is_some(), whole: matches!(ask, Ask::Everything), rows: Vec::new() };
            for pull in &recipe.files {
                let rows = self.file(recipe, pull, ask, folder).await?;
                taken.rows.push((pull.name.clone(), rows));
            }
            // Not every engine keeps to one moment, so the time of the last refresh is read again.
            let after = self.fresh(recipe).await?;
            self.source.end().await?;
            if before == after {
                if ready {
                    std::fs::write(folder.join(MANIFEST), manifest(&recipe.source))?;
                } else if let Some(matching) = &recipe.matching {
                    std::fs::write(folder.join(RECIPE_FILE), serde_json::to_vec_pretty(matching).map_err(io::Error::from)?)?;
                }
                return Ok(Some(taken));
            }
        }
        Err(Failure::Moving)
    }

    async fn fresh(&mut self, recipe: &Recipe) -> Result<Option<DateTime<Utc>>> {
        let Some(fresh) = &recipe.fresh else { return Ok(None) };
        let text = self.source.one("fresh", &fresh.select).await?.ok_or(Failure::NoTime)?;
        let at = moment(&text, fresh.clock).map_err(|why| Failure::Shape { at: "fresh".into(), why: format!("the time {why}") })?;
        if Utc::now() - at > fresh.at_most {
            return Err(Failure::Late { at, most: fresh.at_most.num_minutes() });
        }
        Ok(Some(at))
    }

    async fn file(&mut self, recipe: &Recipe, pull: &Pull, ask: Ask, folder: &Path) -> Result<u64> {
        let name = &pull.name;
        let since = match ask {
            Ask::Since(last) if pull.select.changes => Some(pull.select.since(pull.since(last, recipe.look_back))),
            _ => None,
        };
        let csv = csv::Writer::from_writer(BufWriter::new(File::create(folder.join(format!("{name}.csv")))?));
        let mut writing = Writing { at: name, pull, shape: None, csv };
        self.source.read(name, since.as_ref().unwrap_or(&pull.select), &mut writing).await?;
        writing.csv.flush()?;
        let Some(shape) = writing.shape else { return Err(Failure::Broke { at: name.into() }) };
        let (rows, sums) = (shape.rows, shape.sums);
        if since.is_none() {
            for check in recipe.checks.iter().filter(|c| c.file == *name) {
                self.check(check, rows, &sums).await?;
            }
        }
        Ok(rows)
    }

    async fn check(&mut self, check: &Check, rows: u64, sums: &[(String, i128)]) -> Result<()> {
        let at = format!("the check of {}", check.file);
        let told = self.source.one(&at, &check.select).await?.unwrap_or_else(|| "0".into());
        let told_exact = exact(told.trim()).ok_or_else(|| Failure::Shape { at, why: "the SELECT should give a number".into() })?;
        let (read, what) = match &check.sum {
            None => (i128::from(rows) * exact("1").unwrap_or(1), "rows".to_string()),
            Some(column) => (sums.iter().find(|s| s.0 == *column).map_or(0, |s| s.1), format!("in {column}")),
        };
        if read == told_exact {
            return Ok(());
        }
        Err(Failure::Check { file: check.file.clone(), read: format!("{} {what}", plain(read)), told })
    }
}

/// Millionths written as a number.
fn plain(millionths: i128) -> String {
    let (sign, n) = (if millionths < 0 { "-" } else { "" }, millionths.unsigned_abs());
    let text = format!("{sign}{}.{:06}", n / 1_000_000, n % 1_000_000);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Opens a connection to the server, so that each way it can fail has its own words.
async fn reach(to: &Connection) -> Result<TcpStream> {
    let host = || to.host.clone();
    let looked = tokio::time::timeout(REACH, tokio::net::lookup_host((to.host.as_str(), to.port))).await;
    let mut places: Vec<_> = looked.map_err(|_| Failure::NoAnswer(host()))?.map_err(|_| Failure::NoSuchHost(host()))?.collect();
    if places.is_empty() {
        return Err(Failure::NoSuchHost(host()));
    }
    places.retain(|p| !to.public_only || crate::directory::public(p.ip()));
    if places.is_empty() {
        return Err(Failure::Private(host()));
    }
    match tokio::time::timeout(REACH, TcpStream::connect(&places[..])).await {
        Ok(Ok(stream)) => {
            // An answer that is worked out for a long time must not look like a dead line to what is between.
            let alive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(60));
            socket2::SockRef::from(&stream).set_tcp_keepalive(&alive)?;
            Ok(stream)
        }
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => Err(Failure::Refused(host())),
        _ => Err(Failure::NoAnswer(host())),
    }
}

/// Checks certificates against the public authorities and those the club was given. There is no way to turn it off.
fn tls(to: &Connection) -> Result<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Some(pem) = &to.trust {
        let own: Vec<CertificateDer<'_>> = CertificateDer::pem_slice_iter(pem).collect::<Result<_, _>>().map_err(|_| Failure::TrustFile)?;
        if own.is_empty() || roots.add_parsable_certificates(own).0 == 0 {
            return Err(Failure::TrustFile);
        }
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider())).with_safe_default_protocol_versions();
    Ok(config.map_err(|_| Failure::TrustFile)?.with_root_certificates(roots).with_no_client_auth())
}

/// What was wrong with a certificate, when that is why a connection failed.
fn certificate(to: &Connection, e: &(dyn std::error::Error + 'static)) -> Option<Failure> {
    use rustls::CertificateError as Bad;
    let mut at = Some(e);
    while let Some(e) = at {
        // An io error hides the one it was made from.
        let inner = e.downcast_ref::<io::Error>().and_then(io::Error::get_ref).map(|i| i as &(dyn std::error::Error + 'static));
        if let Some(tls) = [Some(e), inner].into_iter().flatten().find_map(|e| e.downcast_ref::<rustls::Error>()) {
            let why = match tls {
                rustls::Error::InvalidCertificate(Bad::Expired | Bad::ExpiredContext { .. }) => "It has expired. Its owner has to renew it.",
                rustls::Error::InvalidCertificate(Bad::NotValidForName | Bad::NotValidForNameContext { .. }) => {
                    "It is for another name. Use the address exactly as its owner gave it to you."
                }
                rustls::Error::InvalidCertificate(Bad::UnknownIssuer) => {
                    "It is not from a public authority. Ask its owner for the file with their certificates."
                }
                rustls::Error::InvalidCertificate(_) => "It is not in order. Its owner has to look at it.",
                _ => "The encrypted connection could not be made. Its owner has to look at it.",
            };
            return Some(Failure::Certificate { host: to.host.clone(), why: why.into() });
        }
        at = e.source();
    }
    None
}

/// The files hold what members trust a club with, so only this user may look inside.
fn own_folder(folder: &Path) -> io::Result<()> {
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(folder)
}

fn clear(folder: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_never_written_out() {
        let typed = uuid::Uuid::new_v4().to_string();
        let to = Connection {
            host: "db.tidewater.example".into(),
            port: 5432,
            database: "desk".into(),
            user: "reader".into(),
            password: Secret::new(typed.clone()),
            trust: None,
            public_only: false,
        };
        assert!(!format!("{to:?} {to:#?}").contains(&typed));
    }

    #[test]
    fn numbers_are_written_plainly() {
        for text in ["0", "12", "-0.05", "129.5", "1500000.000001"] {
            assert_eq!(plain(exact(text).unwrap_or_default()), text);
        }
    }
}
