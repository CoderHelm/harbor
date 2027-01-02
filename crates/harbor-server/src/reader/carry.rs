//! Carries what people do in Harbor to a club's current system, and what doors ask it.
//!
//! On an own server Harbor calls this itself. On AWS it runs in a function of its own: the API and the worker leave an
//! errand as a file, and the reply comes back as one. The key of the connection is opened here and nowhere else.

use std::net::SocketAddr;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use harbor_core::acting::{
    self, About, Act, Ask, Call, Came, Ended, KeyIn, Kind, Lost, Place, Reply, Settings, Sight, SignedIn, Step, Word, talk, whose_sign_in,
};
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use uuid::Uuid;

use super::Secret;
use super::outside::{Outside, app_at};
use crate::app::Job;
use crate::directory::public;
use crate::files::{Files, TEAM_KINDS};

/// The longest one call may take.
const EACH: Duration = Duration::from_secs(8);
/// The longest one errand may take, whatever it is made of. Nothing is sent after that.
pub const WHOLE: Duration = Duration::from_secs(20);
const CONNECT: Duration = Duration::from_secs(4);
/// No reply to one act or one question is larger.
const MOST: usize = 4 * 1024 * 1024;
/// Whoever asked has gone by now, so the worker is told that there is a reply.
const NOBODY_WAITS: TimeDelta = TimeDelta::seconds(4);
/// Headers that say who asks or where from. Only Harbor's own key says that there.
const NEVER_SENT: [&str; 7] = ["authorization", "proxy-authorization", "cookie", "host", "forwarded", "x-real-ip", "content-length"];

/// Where the system of a test stands. A release has no such thing.
#[cfg(debug_assertions)]
#[derive(Clone)]
pub struct Near {
    pub host: String,
    pub at: SocketAddr,
    pub certificate: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Act(Act),
    Find(Act, DateTime<Utc>),
    Ask(Ask),
    SignIn(MemberSignIn),
}

/// Whose sign-in in the members' own app there this is.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemberSignIn {
    /// Where that app asks. It was sealed for this address, so it cannot be opened for another.
    pub address: String,
    /// The name and the sign-in, for the function that asks and for nobody else.
    pub sealed: String,
}

/// One thing to do or to ask there. It names a connection and never holds its key.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Errand {
    /// The request itself for an act, so that one request is carried once.
    pub id: Uuid,
    pub connection: Uuid,
    pub connector: String,
    pub settings: Settings,
    /// The clock of the club it is for.
    #[serde(default)]
    pub time_zone: String,
    /// Harbor's own name for the request, for systems that keep a note with what is made.
    pub mark: Uuid,
    pub what: What,
    pub asked_at: DateTime<Utc>,
    /// Nothing is sent after this.
    pub until: DateTime<Utc>,
}

/// What came back. It is of the same kind as the errand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Brought {
    Act(Ended<Came>),
    Find(Ended<Sight>),
    Ask(Ended<Word>),
    SignIn(Ended<SignedIn>),
}

impl What {
    fn act(&self) -> Option<Kind> {
        match self {
            Self::Act(act) => Some(act.kind()),
            Self::Find(..) | Self::Ask(_) | Self::SignIn(_) => None,
        }
    }

    /// Nothing was sent, and this is why.
    fn not_reached(&self, why: &str) -> Brought {
        match self {
            Self::Act(_) => Brought::Act(Ended::NotReached(why.into())),
            Self::Find(..) => Brought::Find(Ended::NotReached(why.into())),
            Self::Ask(_) => Brought::Ask(Ended::NotReached(why.into())),
            Self::SignIn(_) => Brought::SignIn(Ended::NotReached(why.into())),
        }
    }
}

fn errand_at(id: Uuid) -> String {
    format!("reading/to-deliver/{id}.json")
}
fn reply_at(id: Uuid) -> String {
    format!("reading/replies/{id}.json")
}

/// Leaves an errand for the function outside the network.
pub async fn send(files: &Files, errand: &Errand) -> anyhow::Result<()> {
    files.put_new(&errand_at(errand.id), serde_json::to_vec(errand)?).await.map(drop)
}

/// What came back, or nothing while there is no reply. It is taken away with [`forget`] once it was used.
pub async fn reply_to(files: &Files, id: Uuid) -> anyhow::Result<Option<Brought>> {
    Ok(files.get(&reply_at(id)).await?.map(|r| serde_json::from_slice(&r)).transpose()?)
}

pub async fn forget(files: &Files, id: Uuid) -> anyhow::Result<()> {
    files.remove(&reply_at(id)).await
}

/// The way to one address, for as long as one errand takes.
struct Line<'a> {
    http: Client,
    base: String,
    host: String,
    about: &'a About,
    settings: &'a Settings,
    key: &'a Secret,
    until: DateTime<Utc>,
}

fn not_sent(words: &str) -> Lost {
    Lost { left: false, words: words.into() }
}

fn may_be_there(words: &str) -> Lost {
    Lost { left: true, words: words.into() }
}

/// The name in an address that is `https`, a name and nothing more.
pub fn member_host(address: &str) -> Option<String> {
    let host = address.strip_prefix("https://")?;
    (Url::parse(address).ok()?.domain() == Some(host) && host.contains('.')).then(|| host.to_string())
}

/// The public addresses behind a name. It is looked up once, and only these are called.
async fn addresses(host: &str) -> Result<Vec<SocketAddr>, Lost> {
    // An address in place of a name was not chosen by the connector, and nobody could check a certificate for it.
    if !matches!(Url::parse(&format!("https://{host}")).ok().and_then(|u| u.domain().map(|d| d == host)), Some(true)) {
        return Err(not_sent("That is not the name of a system."));
    }
    match timeout(CONNECT, tokio::net::lookup_host((host, 443))).await {
        Ok(Ok(found)) => chosen(found),
        _ => Err(not_sent("The address of the system was not found.")),
    }
}

fn chosen(found: impl Iterator<Item = SocketAddr>) -> Result<Vec<SocketAddr>, Lost> {
    let found: Vec<_> = found.filter(|a| public(a.ip())).collect();
    if found.is_empty() { Err(not_sent("The address is inside a private network, and Harbor does not call it.")) } else { Ok(found) }
}

/// Calls these addresses under this name, and never looks the name up again. The certificate has to be for the name.
/// Never without encryption, and never a second time by itself.
fn client(host: &str, at: &[SocketAddr]) -> reqwest::ClientBuilder {
    Client::builder()
        .resolve_to_addrs(host, at)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .http1_only()
        .pool_max_idle_per_host(0)
        .connect_timeout(CONNECT)
        .user_agent("harbor")
}

impl Line<'_> {
    /// Makes one call, if the connector may make it for this.
    async fn call(&self, act: Option<Kind>, call: Call) -> Result<Reply, Lost> {
        // This holds whatever a connector lists.
        if act.is_some_and(Kind::takes_money) || !self.about.allows(act, &call) {
            return Err(not_sent("The connector asked for a call it may not make."));
        }
        if call.headers.iter().any(|(name, _)| NEVER_SENT.contains(&name.to_ascii_lowercase().as_str()) || name.to_ascii_lowercase().starts_with("x-forwarded"))
        {
            return Err(not_sent("The connector asked for a header it may not send."));
        }
        let strange = |_| not_sent("The connector asked for a call that cannot be made.");
        let url = Url::parse(&format!("{}{}", self.base, call.path)).map_err(|_| strange(()))?;
        let path = call.path.split('?').next().unwrap_or_default();
        if url.domain() != Some(self.host.as_str()) || url.path() != path {
            return Err(strange(()));
        }
        let left = (self.until - Utc::now()).to_std().unwrap_or_default().min(EACH);
        if left.is_zero() {
            return Err(not_sent("There was no time left to send it."));
        }
        let method = Method::from_bytes(call.method.as_bytes()).map_err(|_| strange(()))?;
        let mut request = self.http.request(method, url).timeout(left).body(call.body);
        for (name, value) in &call.headers {
            request = request.header(name, value);
        }
        request = match self.about.key {
            KeyIn::Basic { user } => request.basic_auth(self.settings.get(user).map_or("", String::as_str), Some(self.key.open())),
            KeyIn::Bearer => request.bearer_auth(self.key.open()),
            KeyIn::Header(name) => {
                let mut value = HeaderValue::from_str(self.key.open()).map_err(|_| not_sent("The key has a letter that cannot be sent. Type it in again."))?;
                value.set_sensitive(true);
                request.header(HeaderName::from_static(name), value)
            }
        };
        let reply = match request.send().await {
            Ok(reply) => reply,
            Err(e) if e.is_connect() || e.is_builder() => return Err(not_sent("No encrypted connection could be made.")),
            Err(e) => return Err(may_be_there(if e.is_timeout() { "No answer came in time." } else { "The connection ended before the answer came." })),
        };
        if reply.status().is_redirection() {
            return Err(may_be_there("It wanted to send Harbor to another address, and Harbor does not follow."));
        }
        let status = reply.status().as_u16();
        Ok(Reply { status, body: self.read(reply).await? })
    }

    async fn read(&self, mut reply: reqwest::Response) -> Result<String, Lost> {
        let mut bytes = Vec::new();
        while let Some(more) = reply.chunk().await.map_err(|_| may_be_there("The connection ended in the middle of the answer."))? {
            if bytes.len() + more.len() > MOST {
                return Err(may_be_there("The answer was larger than any answer should be."));
            }
            bytes.extend_from_slice(&more);
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // It could send the key back in what it says.
        Ok(if self.key.open().is_empty() { text } else { text.replace(self.key.open(), "(hidden)") })
    }

    async fn talk<T>(&self, act: Option<Kind>, (mark, time_zone): (&str, &str), next: impl Fn(Place<'_>, &[Reply]) -> Step<T>) -> Ended<T> {
        let place = Place { settings: self.settings, mark, time_zone };
        talk(|heard| next(place, heard), |call| self.call(act, call)).await
    }
}

impl Outside {
    /// The addresses to call, and how. `near` is only ever there in a test.
    async fn line<'a>(&self, about: &'a About, settings: &'a Settings, host: String, key: &'a Secret, until: DateTime<Utc>) -> Result<Line<'a>, Lost> {
        #[cfg(debug_assertions)]
        if let Some(near) = self.near.iter().find(|n| n.host == host) {
            let trust = reqwest::Certificate::from_pem(&near.certificate).map_err(|_| not_sent("The certificate of the test cannot be read."))?;
            let http = client(&host, &[near.at]).tls_certs_merge([trust]).build().map_err(|_| not_sent("Harbor could not get ready to call."))?;
            return Ok(Line { http, base: format!("https://{host}:{}", near.at.port()), host, about, settings, key, until });
        }
        let http = client(&host, &addresses(&host).await?).build().map_err(|_| not_sent("Harbor could not get ready to call."))?;
        Ok(Line { http, base: format!("https://{host}"), host, about, settings, key, until })
    }

    /// Does one errand and says what came of it. It never does it twice.
    pub async fn carry(&self, errand: &Errand) -> Brought {
        let (what, act) = (&errand.what, errand.what.act());
        let Some(it) = acting::find(&errand.connector) else { return what.not_reached("This copy of Harbor cannot act in that system.") };
        let about = it.about();
        if act.is_some_and(|act| act.takes_money() || about.can(act).is_none()) {
            return what.not_reached("Harbor does not do this in that system.");
        }
        let opened = async {
            let (host, place) = app_at(&errand.connector, &errand.settings)?;
            Ok::<_, super::outside::Trouble>((host, self.key(errand.connection, &place, None).await?))
        };
        let (host, key) = match opened.await {
            Ok(opened) => opened,
            Err(trouble) => return what.not_reached(&trouble.text),
        };
        let line = match self.line(&about, &errand.settings, host, &key, errand.until).await {
            Ok(line) => line,
            Err(lost) => return what.not_reached(&lost.words),
        };
        let mark = errand.mark.to_string();
        let of = (mark.as_str(), errand.time_zone.as_str());
        match what {
            What::Act(act) => Brought::Act(line.talk(Some(act.kind()), of, |place, heard| it.act(place, act, heard)).await),
            What::Find(act, asked_at) => Brought::Find(line.talk(None, of, |place, heard| it.find(place, act, *asked_at, heard)).await),
            What::Ask(ask) => Brought::Ask(line.talk(None, of, |place, heard| it.ask(place, ask, heard)).await),
            What::SignIn(theirs) => {
                let place = Place { settings: &errand.settings, mark: of.0, time_zone: of.1 };
                // Asked of the connector here as well, whatever was written down before.
                let Some(at) = member_host(&theirs.address).filter(|h| it.members_hosts(&errand.settings).contains(h)) else {
                    return what.not_reached("That is not an address of this system.");
                };
                let (name, token) = match self.member_sign_in(errand.connection, &theirs.address, &theirs.sealed).await {
                    Ok(opened) => opened,
                    Err(trouble) => return what.not_reached(&trouble.text),
                };
                let member = |call| self.as_the_member(errand, &about, at, (&name, &token), call);
                Brought::SignIn(whose_sign_in(&*it, place, &name, member, |call| line.call(None, call)).await)
            }
        }
    }

    /// Asks the members' address one thing as the member. Harbor's key never goes there, and the sign-in of a member goes
    /// nowhere else.
    async fn as_the_member(&self, errand: &Errand, about: &About, host: String, (name, token): (&str, &Secret), call: Call) -> Result<Reply, Lost> {
        let about = About { key: KeyIn::Basic { user: "name" }, calls: about.members, ..about.clone() };
        let settings = Settings::from([("name".to_string(), name.to_string())]);
        self.line(&about, &settings, host, token, errand.until).await?.call(None, call).await
    }

    /// Which rights the key does not have, where the system can say it.
    pub(super) async fn lacks(&self, code: &str, settings: &Settings, host: String, key: &Secret) -> Option<Vec<String>> {
        let it = acting::find(code).filter(|it| it.about().knows_rights)?;
        let about = it.about();
        let line = self.line(&about, settings, host, key, Utc::now() + WHOLE).await.ok()?;
        match line.talk(None, ("", ""), |place, heard| it.ask(place, &Ask::Rights, heard)).await {
            Ended::Said(Word::Lacks(all)) => Some(all),
            _ => None,
        }
    }

    /// Does what an errand file asks and leaves the reply. A queue may hand over one file twice, also at the same moment,
    /// and hands it over again when this stops halfway. The first to write the mark of an act sends it, and nobody after.
    pub async fn carry_file(&self, files: &Files, key: &str) -> anyhow::Result<()> {
        let name = key.strip_prefix("reading/to-deliver/").ok_or_else(|| anyhow::anyhow!("not an errand"))?;
        if let Some((team, name)) = name.split_once('/') {
            let team: Uuid = team.parse()?;
            let its = Files::Within { files: Box::new(files.clone()), place: team.to_string(), kinds: TEAM_KINDS };
            return Box::pin(self.of_team(team).carry_file(&its, &format!("reading/to-deliver/{name}"))).await;
        }
        let Some(file) = files.get(key).await? else { return Ok(()) };
        let errand: Errand = serde_json::from_slice(&file)?;
        let id = errand.id;
        if errand.what.act().is_some() && !files.put_new(&format!("reading/started/{id}"), Vec::new()).await? {
            // Somebody has sent it, or stopped halfway. What came of it is looked up.
            return files.remove(key).await;
        }
        let brought = self.carry(&errand).await;
        files.put_new(&reply_at(id), serde_json::to_vec(&brought)?).await?;
        if errand.what.act().is_some() && Utc::now() - errand.asked_at > NOBODY_WAITS {
            files.put(&format!("jobs/{}.json", Uuid::now_v7()), serde_json::to_vec(&Job::Carried(id))?).await?;
        }
        files.remove(key).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_public_address_of_a_name_is_called() {
        for host in ["127.0.0.1", "169.254.169.254", "[::1]", "[::ffff:169.254.169.254]", "0x7f000001", "a.example/x", "a@b.example", "a.example:444", ""] {
            let lost = addresses(host).await.unwrap_err();
            assert!(!lost.left && lost.words == "That is not the name of a system.", "{host}: {}", lost.words);
        }
        let lost = addresses("localhost").await.unwrap_err();
        assert!(!lost.left && lost.words.contains("private network"), "{}", lost.words);

        let at = |all: &[&str]| all.iter().map(|a| SocketAddr::new(a.parse().unwrap(), 443)).collect::<Vec<_>>();
        let mixed = at(&["10.0.0.1", "1.1.1.1", "::ffff:169.254.169.254", "2606:4700::1111", "fd00:ec2::254", "2002:a00:1::1"]);
        assert_eq!(chosen(mixed.into_iter()).unwrap(), at(&["1.1.1.1", "2606:4700::1111"]));
        assert!(chosen(at(&["::1", "64:ff9b::a00:1"]).into_iter()).is_err());
    }

    /// Answers one encrypted call with these words, and counts who came.
    #[cfg(target_os = "linux")]
    async fn answers(listener: tokio::net::TcpListener, names: &str, words: &'static str) -> (Vec<u8>, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_rustls::rustls::{ServerConfig, crypto::aws_lc_rs, pki_types::PrivateKeyDer};
        let made = rcgen::generate_simple_self_signed([names.to_string()]).unwrap();
        let config = ServerConfig::builder_with_provider(std::sync::Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![made.cert.der().clone()], PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into()))
            .unwrap();
        let (tls, came) = (tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config)), std::sync::Arc::<std::sync::atomic::AtomicUsize>::default());
        let count = came.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Ok(mut stream) = tls.accept(stream).await else { continue };
                let _ = stream.read(&mut [0; 4096]).await;
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{words}", words.len());
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        (made.cert.pem().into_bytes(), came)
    }

    /// `localhost` stands for a name that now leads somewhere else than when it was checked. Linux has every 127.0.0.x.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_name_that_changes_after_the_check_is_called_where_it_was_checked() {
        use std::sync::atomic::Ordering::SeqCst;
        use tokio::net::TcpListener;
        let checked = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let at = checked.local_addr().unwrap();
        let inside = TcpListener::bind(("127.0.0.1", at.port())).await.unwrap();
        assert!(tokio::net::lookup_host(("localhost", at.port())).await.unwrap().all(|a| a != at), "the name leads elsewhere by now");
        let (certificate, came) = answers(checked, "localhost", "the checked one").await;
        let (theirs, inside) = answers(inside, "localhost", "the one inside").await;
        let trust = [certificate, theirs].map(|c| reqwest::Certificate::from_pem(&c).unwrap());
        let http = client("localhost", &[at]).tls_certs_merge(trust).build().unwrap();
        let url = format!("https://localhost:{}/", at.port());
        assert_eq!(http.get(&url).send().await.unwrap().text().await.unwrap(), "the checked one");
        assert_eq!((came.load(SeqCst), inside.load(SeqCst)), (1, 0));

        // The right address with a certificate for another name is not the right system.
        let other = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let at = other.local_addr().unwrap();
        let (certificate, _) = answers(other, "somebody-else.example", "somebody else").await;
        let http = client("localhost", &[at]).tls_certs_merge([reqwest::Certificate::from_pem(&certificate).unwrap()]).build().unwrap();
        assert!(http.get(format!("https://localhost:{}/", at.port())).send().await.unwrap_err().is_connect());
    }
}
