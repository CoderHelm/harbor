//! Carries the calls of a connector to its app. The key is added here, and nowhere else is it known.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use harbor_core::connectors::{About, Call, Connector, Later, Settings, SignIn, Stop, Wire};
use reqwest::header::RETRY_AFTER;
use reqwest::{RequestBuilder, StatusCode, Url};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::directory::PublicOnly;
use crate::reader::Secret;

/// How often the same read is asked again.
const TRIES: u32 = 4;
/// The longest Harbor waits because an app told it to.
const LONGEST_WAIT: Duration = Duration::from_secs(90);
/// No page of an app is larger than this.
const MOST: usize = 32 * 1024 * 1024;

/// Where an app really is, for a test on this machine.
#[cfg(test)]
pub struct Near {
    pub at: std::net::SocketAddr,
    pub certificate: Vec<u8>,
}

pub struct Web<'a> {
    http: reqwest::Client,
    about: &'a About,
    settings: &'a Settings,
    base: String,
    key: &'a Secret,
    token: Option<Secret>,
    /// When the next call may go, so that the app's limit is never reached.
    next: Instant,
}

impl<'a> Web<'a> {
    pub fn new(it: &'a dyn Connector, settings: &'a Settings, key: &'a Secret) -> Result<Self, Stop> {
        let http = Self::client().dns_resolver(Arc::new(PublicOnly)).build();
        Self::with(it, settings, key, http, None)
    }

    #[cfg(test)]
    pub fn near(it: &'a dyn Connector, settings: &'a Settings, key: &'a Secret, near: &Near) -> Result<Self, Stop> {
        let host = it.host(settings)?;
        let certificate = reqwest::Certificate::from_pem(&near.certificate).unwrap();
        let http = Self::client().resolve(&host, near.at).add_root_certificate(certificate).build();
        Self::with(it, settings, key, http, Some(near.at.port()))
    }

    fn client() -> reqwest::ClientBuilder {
        // An app that sends Harbor elsewhere would get the key there as well.
        reqwest::Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(60)).user_agent("harbor")
    }

    fn with(it: &'a dyn Connector, settings: &'a Settings, key: &'a Secret, http: reqwest::Result<reqwest::Client>, port: Option<u16>) -> Result<Self, Stop> {
        let host = it.host(settings)?;
        let http = http.map_err(|_| broke("the app", "Harbor could not get ready to call it."))?;
        let base = port.map_or_else(|| format!("https://{host}"), |p| format!("https://{host}:{p}"));
        Ok(Self { http, about: it.about(), settings, base, key, token: None, next: Instant::now() })
    }

    async fn pace(&mut self) {
        tokio::time::sleep_until(self.next).await;
        self.next = Instant::now() + Duration::from_secs(60) / self.about.per_minute.max(1);
    }

    fn setting(&self, name: &str) -> Result<&str, Stop> {
        self.settings.get(name).map(String::as_str).ok_or_else(|| Stop::shape("Signing in", format!("the connector uses {name}, which it does not ask for")))
    }

    async fn signed(&mut self, request: RequestBuilder) -> Result<RequestBuilder, Stop> {
        Ok(match &self.about.sign_in {
            SignIn::Bearer => request.bearer_auth(self.key.open()),
            SignIn::Header { header } => request.header(header, self.key.open()),
            SignIn::Basic { user } => {
                let both = format!("{}:{}", self.setting(user)?, self.key.open());
                request.header("authorization", format!("Basic {}", STANDARD.encode(both)))
            }
            SignIn::Exchange { path, id } => {
                if self.token.is_none() {
                    let ask = json!({ "client_id": self.setting(id)?, "client_secret": self.key.open(), "grant_type": "client_credentials" });
                    self.pace().await;
                    let answer = self.http.post(format!("{}{path}", self.base)).json(&ask).send().await.map_err(|e| lost("signing in", &e))?;
                    if !answer.status().is_success() {
                        return Err(if answer.status().is_client_error() { Stop::Key } else { broke("signing in", "It had an error of its own.") });
                    }
                    let token = body(answer, "signing in").await?.get("access_token").and_then(Value::as_str).map(String::from).ok_or(Stop::Key)?;
                    self.token = Some(Secret::new(token));
                }
                request.bearer_auth(self.token.as_ref().map_or("", Secret::open))
            }
        })
    }

    async fn go(&mut self, call: Call) -> Result<Value, Stop> {
        if !self.about.allows(&call) {
            return Err(Stop::NotListed(call.path));
        }
        let (at, mut slowed, mut renewed) = (call.path.clone(), false, false);
        let mut url = Url::parse(&format!("{}{}", self.base, call.path)).map_err(|_| broke(&at, "Its address is not one Harbor can call."))?;
        if !call.query.is_empty() {
            url.query_pairs_mut().extend_pairs(&call.query);
        }
        for tries in 1..=TRIES {
            let mut request = match &call.post {
                Some(body) => self.http.post(url.clone()).json(body),
                None => self.http.get(url.clone()),
            };
            request = request.header("accept", "application/json");
            for (name, value) in &call.headers {
                request = request.header(name, value);
            }
            let request = self.signed(request).await?;
            self.pace().await;
            let wait = Duration::from_secs(1 << tries);
            let answer = match request.send().await {
                Ok(answer) => answer,
                Err(e) if tries == TRIES || e.is_builder() => return Err(lost(&at, &e)),
                Err(_) => {
                    tokio::time::sleep(wait).await;
                    continue;
                }
            };
            match answer.status() {
                s if s.is_success() => match body(answer, &at).await {
                    Err(Stop::Broke { .. }) if tries < TRIES => tokio::time::sleep(wait).await,
                    done => return done,
                },
                // A token can run out in the middle of a long read.
                StatusCode::UNAUTHORIZED if self.token.is_some() && !renewed => {
                    renewed = true;
                    self.token = None;
                }
                StatusCode::UNAUTHORIZED => return Err(Stop::Key),
                StatusCode::FORBIDDEN => return Err(Stop::NoRight(at)),
                StatusCode::NOT_FOUND => return Err(Stop::NotThere(at)),
                StatusCode::TOO_MANY_REQUESTS => {
                    slowed = true;
                    let told = answer.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).map(Duration::from_secs);
                    tokio::time::sleep(told.unwrap_or(wait * 2).min(LONGEST_WAIT)).await;
                }
                s if s.is_server_error() => tokio::time::sleep(wait).await,
                s if s.is_redirection() => return Err(broke(&at, "It wanted to send Harbor to another address, and Harbor does not follow.")),
                s => return Err(broke(&at, &format!("It refused the question with the number {}.", s.as_u16()))),
            }
        }
        Err(if slowed { Stop::TooMany } else { broke(&at, "It had an error of its own, and Harbor asked several times.") })
    }
}

fn broke(at: &str, why: &str) -> Stop {
    Stop::Broke { at: at.into(), why: why.into() }
}

/// What the network said can hold the whole address, so it is not repeated.
fn lost(at: &str, e: &reqwest::Error) -> Stop {
    broke(at, if e.is_timeout() { "It took too long." } else { "It could not be reached over an encrypted connection." })
}

async fn body(mut answer: reqwest::Response, at: &str) -> Result<Value, Stop> {
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|e| lost(at, &e))? {
        if bytes.len() + chunk.len() > MOST {
            return Err(Stop::shape(at, "the answer is larger than any page should be"));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Stop::shape(at, "the answer is not JSON"))
}

impl Wire for Web<'_> {
    fn ask(&mut self, call: Call) -> Later<'_, Value> {
        Box::pin(self.go(call))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Mutex;

    use harbor_core::connectors::{Described, PRETEND};
    use rcgen::{CertifiedKey, generate_simple_self_signed};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_rustls::rustls::pki_types::PrivateKeyDer;
    use tokio_rustls::rustls::{ServerConfig, crypto::aws_lc_rs};

    use super::*;

    const KEY: &str = "seven-green-boats";

    /// An app that gives these answers one after the other, and keeps what it was asked.
    async fn app(answers: Vec<String>) -> (Near, Arc<Mutex<Vec<String>>>) {
        let CertifiedKey { cert, signing_key } = generate_simple_self_signed(vec!["tidewater.harbour-cloud.example".to_string()]).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()))
            .unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let near = Near { at: listener.local_addr().unwrap(), certificate: cert.pem().into_bytes() };
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        tokio::spawn(async move {
            for answer in answers {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = tls.accept(stream).await.unwrap();
                let mut buffer = vec![0; 16_384];
                let n = stream.read(&mut buffer).await.unwrap();
                kept.lock().unwrap().push(String::from_utf8_lossy(&buffer[..n]).into_owned());
                stream.write_all(answer.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            }
        });
        (near, asked)
    }

    fn says(status: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
    }

    async fn ask(answers: Vec<String>, about: &str, path: &str) -> (Result<Value, Stop>, Vec<String>) {
        let it = Described::parse(about).unwrap();
        let settings = Settings::from([("account".into(), "tidewater".into()), ("currency".into(), "USD".into()), ("country".into(), "US".into())]);
        let (near, asked) = app(answers).await;
        let key = Secret::new(KEY.into());
        let mut web = Web::near(&it, &settings, &key, &near).unwrap();
        let said = web.ask(Call { path: path.into(), query: vec![("a b".into(), "1&2".into())], ..Call::default() }).await;
        let asked = asked.lock().unwrap().clone();
        (said, asked)
    }

    #[tokio::test]
    async fn the_key_goes_to_the_app_and_into_no_words() {
        let echo = format!("{{\"error\":\"{KEY} is not known\"}}");
        let echo = echo.as_str();
        for (status, body) in [
            ("200 OK", "<html>"),
            ("401 No", echo),
            ("403 No", echo),
            ("404 No", echo),
            ("400 No", echo),
            ("302 There\r\nlocation: https://elsewhere.example/", ""),
        ] {
            let (said, asked) = ask(vec![says(status, body)], PRETEND, "/v2/sites").await;
            assert!(asked[0].contains(&format!("authorization: Bearer {KEY}")) && asked[0].starts_with("GET /v2/sites?a+b=1%262 "), "{}", asked[0]);
            let stop = said.unwrap_err();
            assert!(!format!("{stop} {stop:?}").contains(KEY), "{stop}");
        }
    }

    #[tokio::test]
    async fn a_busy_or_broken_app_is_asked_again_and_a_path_nobody_listed_never() {
        let busy = "HTTP/1.1 429 Slow\r\nretry-after: 0\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string();
        let (said, asked) = ask(vec![busy.clone(), says("200 OK", "{\"rows\":[]}")], PRETEND, "/v2/sites").await;
        assert_eq!((said, asked.len()), (Ok(json!({ "rows": [] })), 2));
        assert_eq!(ask(vec![busy; 4], PRETEND, "/v2/sites").await.0, Err(Stop::TooMany));
        let (said, asked) = ask(vec![], PRETEND, "/v2/keys").await;
        assert_eq!((said, asked.len()), (Err(Stop::NotListed("/v2/keys".into())), 0));
    }

    #[tokio::test]
    async fn a_key_is_changed_for_a_token_and_the_token_is_renewed_once() {
        let about = PRETEND.replace("{ way = \"bearer\" }", "{ way = \"exchange\", path = \"/token\", id = \"account\" }");
        let token = |t: &str| says("200 OK", &format!("{{\"access_token\":\"{t}\"}}"));
        let answers = vec![token("one"), says("401 No", ""), token("two"), says("200 OK", "{}")];
        let (said, asked) = ask(answers, &about, "/v2/sites").await;
        assert_eq!(said, Ok(json!({})));
        assert!(asked[0].starts_with("POST /token ") && asked[0].contains(KEY));
        assert!(asked[1].contains("Bearer one") && asked[3].contains("Bearer two"));
        assert!(!asked[1].contains(KEY) && !asked[3].contains(KEY), "only the page for signing in gets the key itself");
    }
}
