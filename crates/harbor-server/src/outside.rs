//! Calls to the outside. On AWS these run in a function that cannot reach the database, and the
//! functions that can reach it cannot call out. So a parcel is packed on one side and sent on the other.

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use uuid::Uuid;

/// Lets webhooks reach this machine, for someone who is building one. Never set on AWS.
pub static ALLOW_PRIVATE: AtomicBool = AtomicBool::new(false);
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// One thing to send, whole. It holds signatures and never a secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Parcel {
    /// The message or the delivery.
    pub id: Uuid,
    /// Which try this is.
    pub number: i32,
    pub is_message: bool,
    /// When it was handed on, in microseconds. A try that never left gives its number to the next, and this tells the two apart.
    #[serde(default)]
    pub began: i64,
    pub way: Way,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    Http {
        url: String,
        headers: Vec<(String, String)>,
        body: String,
    },
    Email {
        from: String,
        to: String,
        subject: String,
        text: String,
        html: Option<String>,
        /// Such as the two that let a mailbox stop news by itself.
        headers: Vec<(String, String)>,
        /// Where an answer goes. Without one it goes to `from`.
        #[serde(default)]
        replies: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Taken,
    /// Refused for now. It is safe to try again.
    Later,
    /// Refused for good.
    Never,
    /// It left, and nobody can say whether it arrived.
    Unsure,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub id: Uuid,
    pub number: i32,
    pub is_message: bool,
    pub end: End,
    pub status: Option<i32>,
    pub problem: Option<String>,
    pub reference: Option<String>,
    pub took_ms: i32,
}

pub fn mark(id: Uuid, number: i32, began: i64) -> String {
    format!("sent/{id}-{number}-{began}.mark")
}

/// Whether an address is one that everybody can reach.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            let kept_apart = v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_documentation();
            // Ranges for carriers, for protocols and for measuring, and everything from 224 up.
            let reserved = a == 0 || a >= 224 || (a == 100 && (64..128).contains(&b)) || (a == 192 && b == 0 && c == 0) || (a == 198 && (18..20).contains(&b));
            !kept_apart && !reserved
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // Only 2000::/3 is given out for everybody, less the parts that stand for something else:
            // tunnels to IPv4 addresses, and examples.
            (s[0] & 0xe000) == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
        }
    }
}

const PRIVATE: &str = "This address is inside a private network.";

/// What is wrong with an address to call, if anything.
pub fn check_url(url: &str) -> Result<(), &'static str> {
    let uri: Uri = url.parse().map_err(|_| "This is not an address.")?;
    let host = uri.host().filter(|h| !h.is_empty()).ok_or("This is not an address.")?;
    if uri.authority().is_some_and(|a| a.as_str().contains('@')) {
        return Err("Leave the name and password out of the address.");
    }
    if ALLOW_PRIVATE.load(Ordering::Relaxed) {
        return Ok(());
    }
    if uri.scheme_str() != Some("https") {
        return Err("Use an address that starts with https://");
    }
    let ip = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>();
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    if ip.is_ok_and(|ip| !is_public(ip)) || name == "localhost" || name.ends_with(".localhost") {
        return Err(PRIVATE);
    }
    Ok(())
}

/// Looks a name up, and gives back only addresses everybody can reach. The connection is made to
/// what was checked here, so a name cannot point somewhere else a moment later.
struct PublicOnly {
    names: DefaultResolver,
    allow_private: bool,
}

impl std::fmt::Debug for PublicOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PublicOnly")
    }
}

impl Resolver for PublicOnly {
    fn resolve(&self, uri: &Uri, config: &ureq::config::Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.names.resolve(uri, config, timeout)?;
        if !self.allow_private && found.iter().any(|a| !is_public(a.ip())) {
            return Err(ureq::Error::Io(std::io::Error::new(std::io::ErrorKind::PermissionDenied, PRIVATE)));
        }
        Ok(found)
    }
}

fn post(url: &str, headers: &[(String, String)], body: &str, allow_private: bool) -> (End, Option<i32>, Option<String>) {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(ANSWER_WITHIN))
        // A redirect or a proxy could lead somewhere that was not checked.
        .max_redirects(0)
        .proxy(None)
        .http_status_as_error(false)
        .user_agent("Harbor")
        .build();
    let agent = ureq::Agent::with_parts(config, DefaultConnector::default(), PublicOnly { names: DefaultResolver::default(), allow_private });
    let mut request = agent.post(url);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    match request.send(body) {
        Ok(answer) => {
            let status = answer.status();
            let end = match status.as_u16() {
                200..=299 => End::Taken,
                408 | 425 | 429 | 500..=599 => End::Later,
                _ => End::Never,
            };
            let problem = (end != End::Taken).then(|| format!("The server answered {status}."));
            (end, Some(status.as_u16().into()), problem)
        }
        Err(ureq::Error::Io(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => (End::Never, None, Some(PRIVATE.into())),
        Err(ureq::Error::HostNotFound) => (End::Later, None, Some("That address doesn't exist.".into())),
        Err(ureq::Error::Io(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => (End::Later, None, Some("Nothing answers at that address.".into())),
        Err(ureq::Error::Timeout(_)) => (End::Unsure, None, Some("No answer within 10 seconds.".into())),
        Err(e) => (End::Unsure, None, Some(format!("The connection failed: {e}"))),
    }
}

impl Parcel {
    /// The first to store this file decides about the parcel: the function outside sends it, or Harbor takes it back.
    pub fn mark(&self) -> String {
        mark(self.id, self.number, self.began)
    }

    /// Sends a parcel that goes by HTTP.
    pub async fn send(&self) -> Outcome {
        let started = Instant::now();
        let (end, status, problem) = match &self.way {
            Way::Http { url, headers, body } => match check_url(url) {
                Err(why) => (End::Never, None, Some(why.into())),
                Ok(()) => {
                    let (url, headers, body) = (url.clone(), headers.clone(), body.clone());
                    let sent = tokio::task::spawn_blocking(move || post(&url, &headers, &body, ALLOW_PRIVATE.load(Ordering::Relaxed))).await;
                    sent.unwrap_or((End::Unsure, None, Some("Sending stopped halfway.".into())))
                }
            },
            Way::Email { .. } => (End::Never, None, Some("Amazon SES is used only when Harbor runs on AWS.".into())),
        };
        self.outcome(end, status, problem, None, started)
    }

    pub fn outcome(&self, end: End, status: Option<i32>, problem: Option<String>, reference: Option<String>, started: Instant) -> Outcome {
        let took_ms = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
        Outcome { id: self.id, number: self.number, is_message: self.is_message, end, status, problem, reference, took_ms }
    }
}

/// Whether somebody who knows the secret signed this body in the last five minutes.
pub fn signed_by(secret: &str, signature: &str, body: &[u8], now: i64) -> bool {
    let mut parts = signature.split(',');
    let Some(at) = parts.next().and_then(|t| t.strip_prefix("t=")).and_then(|t| t.parse::<i64>().ok()) else { return false };
    if now.abs_diff(at) > 300 {
        return false;
    }
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
    let said = [format!("{at}.").as_bytes(), body].concat();
    parts.filter_map(|p| p.strip_prefix("v1=")).filter_map(|m| hex::decode(m).ok()).any(|m| ring::hmac::verify(&key, &said, &m).is_ok())
}

/// Signs a body: HMAC with SHA-256 over the time, a dot and the body, once for each secret.
pub fn sign(secrets: &[&str], at: i64, body: &str) -> String {
    let marks = secrets.iter().map(|s| {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, s.as_bytes());
        format!(",v1={}", hex::encode(ring::hmac::sign(&key, format!("{at}.{body}").as_bytes()).as_ref()))
    });
    format!("t={at}{}", marks.collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_are_called() {
        let inside = "127.0.0.1 10.1.2.3 172.16.0.1 192.168.1.1 169.254.169.254 100.64.0.1 0.0.0.0 224.0.0.1 255.255.255.255 198.18.0.1 192.0.0.8 \
            ::1 :: fe80::1 fd00:ec2::254 ::ffff:10.0.0.1 ::ffff:8.8.8.8 64:ff9b::a00:1 2002:a00:1::1 2001:db8::1 2001::1 ff02::1";
        for bad in inside.split_whitespace() {
            assert!(!is_public(bad.parse().unwrap()), "{bad}");
        }
        for good in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "2606:4700::1111"] {
            assert!(is_public(good.parse().unwrap()), "{good}");
        }
        for bad in [
            "http://example.com",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https://localhost",
            "https://localhost./",
            "https://a:b@example.com",
            "nonsense",
            "file:///etc/passwd",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert!(check_url("https://example.com:8443/hook?x=1").is_ok());
    }

    #[test]
    fn a_name_that_leads_inside_is_refused_when_it_is_called() {
        let (end, _, problem) = post("https://localhost:9/x", &[], "{}", false);
        assert_eq!((end, problem.as_deref()), (End::Never, Some(PRIVATE)));
        assert_eq!(post("http://localhost:9/x", &[], "{}", true).0, End::Later);
    }

    #[test]
    fn a_signature_fits_one_body_one_secret_and_five_minutes() {
        let secret = crate::auth::secret();
        let signed = sign(&[&secret], 1_700_000_000, "{}");
        assert!(signed_by(&secret, &signed, b"{}", 1_700_000_100));
        assert!(!signed_by(&secret, &signed, b"{ }", 1_700_000_100));
        assert!(!signed_by(&crate::auth::secret(), &signed, b"{}", 1_700_000_100));
        assert!(!signed_by(&secret, &signed, b"{}", 1_700_000_301));
        assert!(["", "t=", "t=1700000000", "v1=00,t=1700000000"].iter().all(|s| !signed_by(&secret, s, b"{}", 1_700_000_000)));
    }

    #[test]
    fn both_secrets_sign_while_one_is_being_changed() {
        let (new, old) = (crate::auth::secret(), crate::auth::secret());
        let signed = sign(&[&new, &old], 1700000000, "{}");
        let one = |s: &str| sign(&[s], 1700000000, "{}").split_once(",v1=").unwrap().1.to_string();
        assert!(signed.starts_with("t=1700000000,v1=") && signed.contains(&one(&new)) && signed.contains(&one(&old)));
        assert_ne!(one(&new), one(&old));
    }
}
